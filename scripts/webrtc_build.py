#!/usr/bin/env python3
"""Builds Google's WebRTC library for the call engine, from Google's source at the milestone pinned
here, with Google's own tools: the iOS xcframework on a Mac, the Android archive on Linux, and the
static library the GPUI client's desktop build links, on Linux for Linux and on a Mac for macOS.
Each app links what this builds rather than a package someone else built, so what parses media from
the network is source we chose, at a milestone we move on our own schedule.

    scripts/webrtc_build.py checkout        fetch the source, or move a checkout to the pinned branch
    scripts/webrtc_build.py build           build this machine's phone platform (checks out first if needed)
    scripts/webrtc_build.py build --platform linux
                                            build the desktop library for Linux x86-64 (on Linux)
    scripts/webrtc_build.py build --platform macos
                                            build the desktop library for macOS arm64 (on a Mac)
    scripts/webrtc_build.py package         pack the Android archive again from the last build's output
                                            (`--platform linux` or `macos`: the desktop library)
    scripts/webrtc_build.py notices --platform linux
                                            write the licences of what a desktop library packaged
                                            already holds (`macos` likewise); `package` does too
    scripts/webrtc_build.py status          what is checked out, and the last build's result

The patches in `scripts/webrtc_patches/` are applied to the checkout after each sync and before
each build (`PATCHES`); the Android audio device module's AudioRecord factory is one.

The checkout is large (30 GB and more) and lives outside the repository, in `~/webrtc-build` unless
`--root` says otherwise, beside Google's `depot_tools`, which the script fetches too. Keep it: a
milestone bump is a `checkout` and a `build`, not another fetch.

`build` takes `--jobs N` to cap the compile jobs; the machine's cores otherwise. An 8 GB Mac
builds both iOS slices in about 17 minutes at 3 jobs without growing its swap. The artifact
(`WebRTC.xcframework`, `libwebrtc.aar`, `linux-x64/`, or `macos-arm64/`) is copied to `--out`,
`target/webrtc/` by default.

A desktop library is built from a phone platform's checkout, whose dependency tree holds the
desktop's as well: Linux's from the Android checkout (`target_os` names `unix` beside `android`),
macOS's from the iOS checkout (`mac` beside `ios`, as `fetch webrtc_ios` writes it), each in
Google's own configuration with Chromium's libc++ (`DESKTOPS`). Its directory holds
`lib/libwebrtc.a` (with libc++ and what else a static library leaves to its executable), on macOS
`lib/libwebrtc_objc.a` (the Objective-C SDK's objects, which an executable links whole), the headers
under `include/`, and `build.json`, how the library's sources were compiled, which whatever compiles
against its headers must match, which archives are linked whole, and on macOS the system frameworks
it links, and `notices.json`, the licence of every library built into it, for the app's attributions.

Needs Python 3.9 or later (what macOS ships), git, network access, and on a Mac Xcode; on Linux
a JDK (`JAVA_HOME`, or `java` on the `PATH`) for the Android archive's Java side.
"""

from __future__ import annotations

import argparse
import html
import json
import os
import platform
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
import zipfile
from dataclasses import dataclass
from pathlib import Path

# The WebRTC milestone the apps build against: a `branch-heads/N` branch of Google's repository,
# N being the Chromium branch of a milestone (`webrtc_branch` in chromiumdash's
# `fetch_milestones?mstone=M`). M157, stable from 2026-11. Move it with a stable release, read
# the release notes between, and rebuild on both platforms.
WEBRTC_BRANCH = "8103"
WEBRTC_MILESTONE = "M157"

# Our changes to Google's source, applied to the checkout after its sync: each is a unified diff
# against the pinned milestone, with the reason at its head, in `scripts/webrtc_patches/`. A
# patch that no longer applies after a milestone bump is rewritten for the new source.
PATCHES = sorted((Path(__file__).resolve().parent / "webrtc_patches").glob("*.patch"))

# The lowest iOS the app runs on, as its Xcode project says.
IOS_DEPLOYMENT_TARGET = "15.0"
# The device, and the simulator on the Macs that build and test the app. Intel simulators are
# not built for.
IOS_ARCHS = ["device:arm64", "simulator:arm64"]
# Phones, older phones, and the emulator.
ANDROID_ARCHS = ["arm64-v8a", "armeabi-v7a", "x86_64"]

DEPOT_TOOLS = "https://chromium.googlesource.com/chromium/tools/depot_tools.git"


# What a desktop library is built with, shared by every desktop: a release build without tests,
# tools, or Rust (the GPUI client is Rust, and a second copy of Rust's standard library in the
# archive would collide with its own), with RTTI so a class the shim derives from one of WebRTC's
# has the base's type information to link against. It keeps Google's own configuration otherwise:
# Chromium's libc++, in its own namespace (`std::__Cr`), which the archive carries with its ABI
# library. H.264 stays off in WebRTC's own software codecs, as it is in every build here; macOS
# encodes and decodes it through VideoToolbox (`MACOS_GN_ARGS`).
DESKTOP_GN_ARGS = {
    "is_debug": False,
    "is_component_build": False,
    "use_rtti": True,
    "rtc_include_tests": False,
    "rtc_build_examples": False,
    "rtc_build_tools": False,
    "rtc_enable_protobuf": False,
    "rtc_rust": False,
    "treat_warnings_as_errors": False,
    "symbol_level": 0,
}
# Linux: Debian's sysroot, so the library asks no more of the C library than the oldest Linux
# Chromium runs on. PipeWire is loaded at run time (`rtc_link_pipewire` stays false), so a machine
# without it still runs calls.
LINUX_GN_ARGS = {"target_os": "linux", "target_cpu": "x64", **DESKTOP_GN_ARGS}
# Built on a Mac, the build's host tools are linked against the macOS SDK with clang's default
# library path `/usr/local/lib` among the search paths, a directory the SDK does not have. lld
# complains of it, the build makes linker warnings fatal, and nothing needs the directory.
APPLE_HOST_GN_ARGS = {"fatal_linker_warnings": False}
# macOS on Apple silicon, for the oldest macOS the GPUI client's bundle asks for
# (`client/gpui/desktop/macos/bundle.py`, `MACOSX_DEPLOYMENT_TARGET`), as Debian's sysroot is the
# oldest Linux; what WebRTC uses of a later macOS (ScreenCaptureKit) it checks for as it runs.
MACOS_GN_ARGS = {
    "target_os": "mac",
    "target_cpu": "arm64",
    "mac_deployment_target": "12.0",
    **DESKTOP_GN_ARGS,
    **APPLE_HOST_GN_ARGS,
}
# What every desktop library is built from: the library itself; the audio device module that plays
# a generated tone for a microphone, which the GPUI client's checks join calls with; and the C++
# standard library and its ABI library, which a static library leaves to the executable linking
# it. Each target but the first is added to the archive from its objects, with those of every
# target it depends on that the library leaves out (`Build.added_labels`).
DESKTOP_TARGETS = [
    "webrtc",
    "modules/audio_device:test_audio_device_module",
    "buildtools/third_party/libc++",
    "buildtools/third_party/libc++abi",
]
# The directories whose headers the shim may include, relative to the checkout's `src`.
DESKTOP_HEADER_DIRS = [
    "api",
    "audio",
    "call",
    "common_audio",
    "common_video",
    "logging",
    "media",
    "modules",
    "p2p",
    "pc",
    "rtc_base",
    "stats",
    "system_wrappers",
    "video",
    "third_party/abseil-cpp/absl",
    "third_party/libyuv/include",
    "third_party/libc++/src/include",
    "third_party/libc++abi/src/include",
    "buildtools/third_party/libc++",
]

# The licences of what a desktop library holds that WebRTC's own licence generator
# (`tools_webrtc/libs/generate_licenses.py`) leaves out, relative to the checkout's `src`: code
# vendored inside a library it names, and headers no target of its own stands for.
# `Build.write_notices` refuses a library holding third-party code neither names.
FURTHER_NOTICES = {
    "fastfeat": "third_party/libaom/source/libaom/third_party/fastfeat/LICENSE",
    "pipewire": "third_party/pipewire/LICENSE",
    "vector": "third_party/libaom/source/libaom/third_party/vector/LICENSE",
    "x86inc": "third_party/libaom/source/libaom/third_party/x86inc/LICENSE",
}
# What a desktop library's notices are called in its artifact, which `client/gpui/webrtc/library.rs`
# reads.
NOTICES = "notices.json"
# The name of each third-party directory a path goes through, outermost first.
THIRD_PARTY = re.compile(r"(?:^|/)third_party/([^/\s\"]+)/")


@dataclass(frozen=True)
class Desktop:
    """A desktop library: built on `host` from the checkout of the phone platform `checkout`, in
    `src/<build_dir>`, and packaged to `--out`'s `<artifact>/`."""

    host: str
    checkout: str
    gn_args: dict[str, object]
    build_dir: str
    artifact: str
    # Beyond `DESKTOP_TARGETS`.
    targets: list[str]
    # The modules whose headers the shim reads for cameras and shared screens, whose definitions
    # `build.json` records beside the library's (`captureDefines`).
    capture_modules: list[str]
    # Beyond `DESKTOP_HEADER_DIRS`.
    header_dirs: list[str]
    # Whether Apple's linker links the library: `build.json` names the system frameworks it links
    # (`frameworks`, `weakFrameworks`), and the Objective-C SDK's objects are an archive linked
    # whole (`wholeArchives`).
    apple: bool


DESKTOPS = {
    "linux": Desktop(
        host="Linux",
        checkout="android",
        gn_args=LINUX_GN_ARGS,
        build_dir="out_linux",
        artifact="linux-x64",
        targets=[],
        capture_modules=[
            "//modules/desktop_capture:desktop_capture",
            "//modules/video_capture:video_capture_internal_impl",
        ],
        header_dirs=[],
        apple=False,
    ),
    # WebRTC's capture module has no camera on macOS (`video_capture_internal_impl` builds none
    # there); its Objective-C SDK's AVFoundation capturer is the camera instead. H.264 is
    # VideoToolbox's, through the SDK's encoder and decoder factories, which its native API makes
    # C++ ones, as it makes the SDK's frames C++ frames. Their headers are under `sdk/objc`.
    "macos": Desktop(
        host="Darwin",
        checkout="ios",
        gn_args=MACOS_GN_ARGS,
        build_dir="out_mac",
        artifact="macos-arm64",
        targets=["sdk:videotoolbox_objc", "sdk:videocapture_objc", "sdk:native_api"],
        capture_modules=["//modules/desktop_capture:desktop_capture"],
        header_dirs=["sdk/objc"],
        apple=True,
    ),
}


def phone_platform() -> str:
    """The phone platform this machine builds for, which names its checkout."""
    system = platform.system()
    if system == "Darwin":
        return "ios"
    if system == "Linux":
        return "android"
    sys.exit(f"WebRTC is built for iOS on a Mac and for Android and Linux on Linux, not on {system}")


def full_label(target: str) -> str:
    """The GN label of a target as ninja names it: `webrtc` is the root's, and a directory alone
    names the target called as its last part."""
    if ":" in target:
        return f"//{target}"
    if "/" not in target:
        return f"//:{target}"
    return f"//{target}:{target.rsplit('/', 1)[-1]}"


def gn_value(value: object) -> str:
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, int):
        return str(value)
    return f'"{value}"'


class Build:
    def __init__(self, root: Path, out: Path, target: str | None = None) -> None:
        # Both are used from other working directories (the build's own), so neither may stay
        # relative to this one.
        self.root = root.resolve()
        self.out = out.resolve()
        checkout = phone_platform()
        self.platform = target or checkout
        self.desktop = DESKTOPS.get(self.platform)
        if self.desktop is not None and self.desktop.checkout != checkout:
            sys.exit(
                f"the {self.platform} desktop library is built on {self.desktop.host}, from the "
                f"{self.desktop.checkout} checkout"
            )
        if self.platform in ("android", "ios") and self.platform != checkout:
            sys.exit(f"{self.platform} is not built on this machine; {checkout} is")
        self.depot_tools = root / "depot_tools"
        self.checkout = root / checkout
        self.src = self.checkout / "src"

    def env(self) -> dict[str, str]:
        """The build's environment: depot_tools first on the path, and before it depot_tools'
        own Python. macOS's `/usr/bin/python3` is a shim that resolves through Xcode's developer
        directory, and the Chromium toolchain's linker driver runs `python3` with that directory
        pointed at a linked SDK, where the shim gives up."""
        env = dict(os.environ)
        env["PATH"] = os.pathsep.join(
            [str(self.depot_tools / "python-bin"), str(self.depot_tools), env.get("PATH", "")]
        )
        if self.checkout.name == "android" and "JAVA_HOME" not in env:
            java = shutil.which("java")
            if java is not None:
                env["JAVA_HOME"] = str(Path(java).resolve().parent.parent)
        # Google's tools would otherwise offer to report usage.
        env["DEPOT_TOOLS_METRICS"] = "0"
        return env

    def run(self, command: list[str], cwd: Path) -> None:
        print("+", " ".join(command), flush=True)
        subprocess.run(command, cwd=cwd, env=self.env(), check=True)

    def commit_of(self, ref: str) -> str | None:
        """The commit `ref` names in the checkout, `None` without a checkout or such a ref."""
        if not (self.src / ".git").exists():
            return None
        found = subprocess.run(
            ["git", "rev-parse", "--verify", "--quiet", ref],
            cwd=self.src,
            capture_output=True,
            text=True,
        )
        return found.stdout.strip() or None

    def on_pinned_branch(self) -> bool:
        """Whether the checkout is at the pinned branch's head, which it is checked out as a
        detached commit, not a local branch."""
        head = self.commit_of("HEAD")
        return head is not None and head == self.commit_of(f"refs/branch-heads/{WEBRTC_BRANCH}")

    def fetch_depot_tools(self) -> None:
        if not self.depot_tools.exists():
            self.root.mkdir(parents=True, exist_ok=True)
            self.run(["git", "clone", "--quiet", DEPOT_TOOLS, str(self.depot_tools)], self.root)
        # Its own first run bootstraps the Python it brings.
        self.run([str(self.depot_tools / "ensure_bootstrap")], self.root)

    def do_checkout(self) -> None:
        self.fetch_depot_tools()
        if not self.src.exists():
            self.checkout.mkdir(parents=True, exist_ok=True)
            # Without history: a checkout is for building one pinned branch, not for reading
            # the repository's past, and the dependency tree is tens of gigabytes as it is.
            self.run(
                ["fetch", "--nohooks", "--no-history", f"webrtc_{self.checkout.name}"], self.checkout
            )
        ref = f"refs/branch-heads/{WEBRTC_BRANCH}"
        self.run(["git", "fetch", "--quiet", "--depth", "1", "origin", f"{ref}:{ref}"], self.src)
        self.run(["git", "checkout", "--quiet", ref], self.src)
        self.run(["gclient", "sync", "--with_branch_heads", "-D"], self.src)
        self.apply_patches()

    def patch_applied(self, patch: Path) -> bool:
        return subprocess.run(
            ["git", "apply", "--reverse", "--check", str(patch)], cwd=self.src, capture_output=True
        ).returncode == 0

    def apply_patches(self) -> None:
        """Applies each patch in `PATCHES` the checkout does not already carry."""
        for patch in PATCHES:
            if self.patch_applied(patch):
                continue
            self.run(["git", "apply", str(patch)], self.src)

    def do_build(self, jobs: int | None) -> None:
        if not self.on_pinned_branch():
            self.do_checkout()
        self.apply_patches()
        started = time.monotonic()
        self.out.mkdir(parents=True, exist_ok=True)
        if self.platform == "ios":
            artifact = self.build_ios(jobs)
            target = self.out / artifact.name
            if target.is_dir():
                shutil.rmtree(target)
            shutil.copytree(artifact, target, symlinks=True)
        elif self.desktop is not None:
            self.build_desktop(jobs)
            target = self.package_desktop()
        else:
            self.build_android(jobs)
            target = self.package_android()
        minutes = (time.monotonic() - started) / 60
        print(f"built {WEBRTC_MILESTONE} ({WEBRTC_BRANCH}) in {minutes:.1f} min: {target}")

    def build_ios(self, jobs: int | None) -> Path:
        script = self.src / "tools_webrtc" / "ios" / "build_ios_libs.py"
        # The script drives the build through siso with as many local jobs as there are cores
        # and offers no way to say fewer, so the cap is written into its command line, into
        # Google's script as it stands, and taken out again after.
        if jobs is not None:
            self.run(["git", "checkout", "--quiet", "--", str(script)], self.src)
            ninja_line = "        'ninja',\n"
            text = script.read_text()
            if text.count(ninja_line) != 1:
                sys.exit(f"{script} no longer runs ninja where the job cap is written; see build_ios")
            script.write_text(
                text.replace(ninja_line, f"        'ninja', '-local_jobs', '{jobs}',\n")
            )
        try:
            # Every build starts from nothing (the script's `--clean` only deletes, so it is a
            # run of its own). Build state kept between builds names the Xcode SDK it was made
            # with, and an Xcode update between builds removes that SDK, after which the linker
            # runs with no system root and fails on a path it then looks for.
            self.run(["python3", str(script), "--clean"], self.src)
            self.run(
                [
                    "python3",
                    str(script),
                    "--build_config",
                    "release",
                    "--arch",
                    *IOS_ARCHS,
                    "--deployment-target",
                    IOS_DEPLOYMENT_TARGET,
                    "--extra-gn-args",
                    *(f"{name}={gn_value(value)}" for name, value in APPLE_HOST_GN_ARGS.items()),
                ],
                self.src,
            )
        finally:
            if jobs is not None:
                self.run(["git", "checkout", "--quiet", "--", str(script)], self.src)
        return self.src / "out_ios_libs" / "WebRTC.xcframework"

    @property
    def android_build_dir(self) -> Path:
        # Google's script insists on building inside the source tree.
        return self.src / "out_aar"

    def build_android(self, jobs: int | None) -> None:
        build_dir = self.android_build_dir
        # From nothing, as on iOS.
        shutil.rmtree(build_dir, ignore_errors=True)
        command = [
            "python3",
            str(self.src / "tools_webrtc" / "android" / "build_aar.py"),
            "--build-dir",
            str(build_dir),
            "--output",
            str(build_dir / "libwebrtc.aar"),
            "--arch",
            *ANDROID_ARCHS,
        ]
        if jobs is not None:
            # One argument, since the switch itself begins with a dash.
            command.append(f"--extra-ninja-switches=-local_jobs={jobs}")
        self.run(command, self.src)

    def package_android(self) -> Path:
        """Writes `libwebrtc.aar` to `out` from the last Android build, with the Java classes
        Google's archive leaves out.

        The Java API's native methods are declared on classes jni_zero generates (`org.webrtc.*Jni`
        for each class with natives, and `J.N`, the one class whose natives the library exports,
        under hashed names). Google's `build_aar.py` packs the `libwebrtc` jar alone, whose
        `dist_jar` takes its direct dependencies only, so the `*Jni` classes are left out, and
        `J.N` is generated for each application that links the library (`generate-final` of
        `jni_zero.py`, which the build runs for Google's own example apps and no one else), so
        an app linking the archive as it comes fails on the first native method with
        `NoClassDefFoundError`. The `*Jni` classes are taken from the jars the build compiled
        them into, and `J.N` is generated here with the command the build would run for an
        app, compiled against the archive's classes, and both are added to its `classes.jar`."""
        build_dir = self.android_build_dir
        built = build_dir / "libwebrtc.aar"
        if not built.exists():
            sys.exit(f"no archive at {built}; build first")
        # The Java side is the same for every architecture; `build_aar.py` takes it from the first.
        out = build_dir / ANDROID_ARCHS[0]
        scratch = self.out / "android-jni"
        shutil.rmtree(scratch, ignore_errors=True)
        scratch.mkdir(parents=True)
        # The generator's command line, as the build wrote it for the library's own registration
        # target, with the outputs moved here: its flags (hashed names, safe pointers) must be the
        # build's own, since the library exports what they say.
        rules = (out / "toolchain.ninja").read_text()
        found = re.search(
            r"^  command = (python3 \.\./\.\./third_party/jni_zero/jni_zero\.py generate-final .*"
            r"libjingle_peerconnection_so__jni_registration\.srcjar.*)$",
            rules,
            re.MULTILINE,
        )
        if found is None:
            sys.exit(f"{out / 'toolchain.ninja'} has no registration rule for libjingle_peerconnection_so; see package_android")
        command = shlex.split(found.group(1))
        srcjar = scratch / "registration.srcjar"
        # The generator writes its outputs' paths into the depfile and takes them relative to the
        # build directory alone.
        for flag, value in (("--srcjar-path", srcjar), ("--depfile", scratch / "registration.d")):
            command[command.index(flag) + 1] = os.path.relpath(value, out)
        self.run(command, out)
        sources = scratch / "sources"
        with zipfile.ZipFile(srcjar) as generated:
            generated.extractall(sources)
        classes = scratch / "classes"
        classes.mkdir()
        android_jar = sorted((self.src / "third_party" / "android_sdk" / "public" / "platforms").glob("android-*/android.jar"))
        if not android_jar:
            sys.exit(f"no android.jar under {self.src / 'third_party/android_sdk/public/platforms'}")
        classpath = [
            out / "lib.java" / "sdk" / "android" / "libwebrtc.jar",
            out / "obj" / "third_party" / "jni_zero" / "jni_zero_java.javac.jar",
            android_jar[-1],
        ]
        javac = self.src / "third_party" / "jdk" / "current" / "bin" / "javac"
        self.run(
            [str(javac), "-d", str(classes), "-cp", os.pathsep.join(map(str, classpath)), "-proc:none",
             "--release", "17", "-nowarn", *map(str, sources.rglob("*.java"))],
            out,
        )
        added: dict[str, bytes] = {}
        for path in sorted(classes.rglob("*.class")):
            added[path.relative_to(classes).as_posix()] = path.read_bytes()
        # The generated `*Jni` classes, from the jar of each `generate_jni` target's Java.
        for jar in sorted(out.glob("obj/**/*_jni_java.javac.jar")):
            with zipfile.ZipFile(jar) as compiled:
                for name in compiled.namelist():
                    if re.search(r"Jni(\$[^/]*)?\.class$", name):
                        added.setdefault(name, compiled.read(name))
        target = self.out / "libwebrtc.aar"
        with zipfile.ZipFile(built) as archive, tempfile.NamedTemporaryFile(
            dir=self.out, suffix=".aar", delete=False
        ) as temporary:
            with zipfile.ZipFile(temporary, "w", zipfile.ZIP_DEFLATED) as packed:
                for entry in archive.infolist():
                    if entry.filename != "classes.jar":
                        packed.writestr(entry, archive.read(entry))
                        continue
                    with zipfile.ZipFile(archive.open(entry)) as before, tempfile.TemporaryFile() as jar:
                        with zipfile.ZipFile(jar, "w", zipfile.ZIP_DEFLATED) as after:
                            for member in before.infolist():
                                after.writestr(member, before.read(member))
                                added.pop(member.filename, None)
                            for name, data in sorted(added.items()):
                                after.writestr(name, data)
                        jar.seek(0)
                        packed.writestr("classes.jar", jar.read())
        # A temporary file is made private; the archive is read by the app's build like any file.
        os.chmod(temporary.name, 0o644)
        Path(temporary.name).replace(target)
        print(f"packaged {target} with {len(added)} JNI classes added to classes.jar")
        return target

    @property
    def desktop_build_dir(self) -> Path:
        # Google's build insists on building inside the source tree, as for Android.
        assert self.desktop is not None
        return self.src / self.desktop.build_dir

    @property
    def desktop_artifact(self) -> Path:
        assert self.desktop is not None
        return self.out / self.desktop.artifact

    @property
    def siso(self) -> Path:
        return self.src / "third_party" / "siso" / "cipd" / "siso"

    @property
    def llvm_ar(self) -> Path:
        return self.src / "third_party" / "llvm-build" / "Release+Asserts" / "bin" / "llvm-ar"

    @property
    def desktop_targets(self) -> list[str]:
        assert self.desktop is not None
        return [*DESKTOP_TARGETS, *self.desktop.targets]

    def check_target_os(self) -> None:
        """Refuses a checkout whose `.gclient` leaves the desktop's operating system out, whose
        dependencies its sync would then not have fetched."""
        assert self.desktop is not None
        wanted = {"linux": "unix", "macos": "mac"}[self.platform]
        gclient: dict[str, object] = {}
        exec((self.checkout / ".gclient").read_text(), gclient)
        if wanted not in gclient.get("target_os", []):
            sys.exit(
                f"{self.checkout / '.gclient'} has no {wanted!r} in target_os; add it and run "
                "`checkout` before building the desktop library"
            )

    def build_desktop(self, jobs: int | None) -> None:
        assert self.desktop is not None
        self.check_target_os()
        build_dir = self.desktop_build_dir
        # From nothing, as on the phones.
        shutil.rmtree(build_dir, ignore_errors=True)
        args = " ".join(f"{name}={gn_value(value)}" for name, value in self.desktop.gn_args.items())
        self.run(
            ["python3", str(self.depot_tools / "gn.py"), "gen", str(build_dir), f"--args={args}"],
            self.src,
        )
        command = [str(self.siso), "ninja", "-C", str(build_dir)]
        if jobs is not None:
            command.append(f"-local_jobs={jobs}")
        self.run([*command, *self.desktop_targets], self.src)

    def gn_desc(self, target: str, *what: str) -> list[str]:
        """`gn desc`'s list of `what` for `target` in the desktop build, one entry a line."""
        described = subprocess.run(
            ["python3", str(self.depot_tools / "gn.py"), "desc", str(self.desktop_build_dir), target, *what],
            cwd=self.src,
            env=self.env(),
            capture_output=True,
            text=True,
            check=True,
        )
        return [line.strip() for line in described.stdout.splitlines() if line.strip()]

    def gn_described(self, target: str) -> dict[str, object]:
        """`gn desc`'s whole description of `target` in the desktop build, in which a field the
        target leaves unset is absent (asked for alone, such a field is an error)."""
        described = subprocess.run(
            ["python3", str(self.depot_tools / "gn.py"), "desc", "--format=json",
             str(self.desktop_build_dir), target],
            cwd=self.src,
            env=self.env(),
            capture_output=True,
            text=True,
            check=True,
        )
        return json.loads(described.stdout)[target]

    def objects_of(self, label: str) -> list[Path]:
        """The objects `label` compiled, in `obj/<its directory>/<its name>/`."""
        directory, name = label.removeprefix("//").split(":")
        return sorted((self.desktop_build_dir / "obj" / directory / name).glob("*.o"))

    def added_labels(self) -> tuple[list[str], set[str]]:
        """The targets whose objects are added to the library, and the library's own dependencies.
        Those added are each target after the first in `desktop_targets`, and every target it
        depends on that the library leaves out. The library is complete of its own dependencies
        but for the C++ standard library, which Chromium leaves to executables, so a target named
        here is added whether or not the library depends on it."""
        library, *named = [full_label(target) for target in self.desktop_targets]
        within = set(self.gn_desc(library, "deps", "--all"))
        labels: list[str] = []
        for target in named:
            # A label with a toolchain is a tool run on the build machine, linked into nothing here.
            depended = [label for label in self.gn_desc(target, "deps", "--all") if "(" not in label]
            for label in [target, *(label for label in depended if label not in within)]:
                if label not in labels:
                    labels.append(label)
            # A group or a target of headers alone compiles nothing; one named here must have.
            if not self.objects_of(target):
                directory, name = target.removeprefix("//").split(":")
                sys.exit(f"nothing was built in obj/{directory}/{name}; see DESKTOP_TARGETS")
        return labels, within

    def check_categories(self, library: Path, whole_library: Path) -> None:
        """Refuses a library holding an Objective-C category in an object the archive linked whole
        lacks, which an executable would leave out (`package_desktop`)."""
        llvm_nm = self.src / "third_party" / "llvm-build" / "Release+Asserts" / "bin" / "llvm-nm"

        def members_with_categories(archive: Path) -> set[str]:
            listed = subprocess.run(
                [str(llvm_nm), "--print-file-name", "--defined-only", str(archive)],
                capture_output=True,
                text=True,
                check=True,
            )
            members = set()
            for line in listed.stdout.splitlines():
                # `<archive>:<member>: <address> <type> <symbol>`
                located, _, symbol = line.rpartition(" ")
                if symbol.startswith("__OBJC_$_CATEGORY_"):
                    members.add(located.split(":")[1])
            return members

        missing = members_with_categories(library) - members_with_categories(whole_library)
        if missing:
            sys.exit(
                f"{library.name} holds Objective-C categories outside {whole_library.name}, "
                f"which no executable would link: {', '.join(sorted(missing))}"
            )

    def package_desktop(self) -> Path:
        """Writes the desktop's artifact to `out` from its last build: `lib/libwebrtc.a` (the
        library, with the objects of `added_labels`), `lib/libwebrtc_objc.a` (the Objective-C
        SDK's objects, where it has any), the headers under `include/`, and `build.json`, how the
        library's sources were compiled, which the shim must be compiled as."""
        assert self.desktop is not None
        build_dir = self.desktop_build_dir
        built = build_dir / "obj" / "libwebrtc.a"
        if not built.exists():
            sys.exit(f"no library at {built}; build first")
        target = self.desktop_artifact
        shutil.rmtree(target, ignore_errors=True)
        (target / "lib").mkdir(parents=True)
        library = target / "lib" / "libwebrtc.a"
        shutil.copyfile(built, library)
        # Appended (`q`), never replaced (`r`): the archive's members are named by their files'
        # base names alone, and libc++'s `random.o` or `hash.o` would replace WebRTC's or
        # Abseil's of the same name.
        added, within = self.added_labels()
        self.run(
            [str(self.llvm_ar), "qs", str(library), *map(str, self.added_objects(added))], build_dir
        )
        # On Apple's systems the Objective-C SDK's objects, the library's own among them, are an
        # archive of their own too, which every executable links whole: a category
        # (`NSString+StdString`, `RTCVideoCodecInfo+Private`) defines no symbol anything refers
        # to, so a linker taking from an archive only the objects referred to leaves it out, and
        # its methods are missing when called. Apple's linker takes such objects with `-ObjC`,
        # which applies to the whole executable and which a crate's build script cannot give the
        # executables depending on it; an archive linked whole needs nothing of them. The
        # library's copies stay in `libwebrtc.a`, never taken, since the whole archive defines
        # everything they do.
        whole: list[str] = []
        objc = [
            o
            for label in [*added, *sorted(label for label in within if "(" not in label)]
            if self.is_sdk(label)
            for o in self.objects_of(label)
        ]
        if objc:
            whole_library = target / "lib" / "libwebrtc_objc.a"
            self.run([str(self.llvm_ar), "qs", str(whole_library), *map(str, objc)], build_dir)
            whole.append("webrtc_objc")
            self.check_categories(library, whole_library)
        include = target / "include"
        for directory in [*DESKTOP_HEADER_DIRS, *self.desktop.header_dirs]:
            source = self.src / directory
            for header in source.rglob("*"):
                # libc++'s headers have no suffix.
                if not header.is_file() or header.suffix not in (".h", ".inc", ""):
                    continue
                copied = include / header.relative_to(self.src)
                copied.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(header, copied)
        # How a WebRTC source is compiled: the definitions every header is read with (the
        # platform, what was built in, whether checks are on, libc++'s ABI), the include
        # directories, and the flags of C and C++, as GN gives them, relative to the build
        # directory. A header read otherwise lays its classes out differently.
        described = {
            what: self.gn_desc("//pc:peer_connection", what)
            for what in ("defines", "include_dirs", "cflags", "cflags_cc")
        }
        # The capture modules are compiled with definitions of their own (PipeWire's and X11's),
        # which their classes' layouts depend on, so what reads their headers needs them too.
        captured = {
            define
            for module in self.desktop.capture_modules
            for define in self.gn_desc(module, "defines")
            if define not in described["defines"]
        }
        # The system frameworks the library and what is added to it link, which an executable
        # linking the archive links in their place; a weak one may be missing from an older macOS.
        frameworks: dict[str, list[str]] = {}
        if self.desktop.apple:
            for what, key in (("frameworks", "frameworks"), ("weak_frameworks", "weakFrameworks")):
                names: list[str] = []
                for label in self.desktop_targets:
                    for name in self.gn_described(full_label(label)).get(what, []):
                        name = name.removesuffix(".framework")
                        if name not in names:
                            names.append(name)
                frameworks[key] = names
        (target / "build.json").write_text(
            json.dumps(
                {
                    "milestone": WEBRTC_MILESTONE,
                    "branch": WEBRTC_BRANCH,
                    "gnArgs": self.desktop.gn_args,
                    **{
                        {"include_dirs": "includeDirs", "cflags_cc": "cflagsCc"}.get(what, what): value
                        for what, value in described.items()
                    },
                    "captureDefines": sorted(captured),
                    "wholeArchives": whole,
                    **frameworks,
                },
                indent=2,
            )
            + "\n"
        )
        self.write_notices(self.added_objects(added))
        return target

    def is_sdk(self, label: str) -> bool:
        """Whether `label` is of the Objective-C SDK, whose objects are an archive of their own."""
        assert self.desktop is not None
        return self.desktop.apple and label.startswith("//sdk:")

    def added_objects(self, added: list[str]) -> list[Path]:
        """The objects `package_desktop` appends to the library, of the targets `added_labels`
        gives."""
        return [o for label in added if not self.is_sdk(label) for o in self.objects_of(label)]

    def library_objects(self) -> list[Path]:
        """The objects the build archived into its own `libwebrtc.a`, in order, as its ninja file
        lists them."""
        rules = self.desktop_build_dir / "obj" / "webrtc.ninja"
        found = re.search(r"^build obj/libwebrtc\.a: alink ([^|\n]*)", rules.read_text(), re.MULTILINE)
        if found is None:
            sys.exit(f"{rules} does not say what obj/libwebrtc.a is made of; see library_objects")
        return [self.desktop_build_dir / path for path in found.group(1).split()]

    def check_members(self, library: Path, objects: list[Path]) -> None:
        """Refuses a library that is not `objects`, byte for byte and in order: one of another
        build, whose notices this build cannot give."""
        listed = subprocess.run(
            [str(self.llvm_ar), "t", str(library)], capture_output=True, text=True, check=True
        )
        same = listed.stdout.splitlines() == [o.name for o in objects]
        if same:
            held = subprocess.run(
                [str(self.llvm_ar), "p", str(library)], capture_output=True, check=True
            ).stdout
            at = 0
            for path in objects:
                compiled = path.read_bytes()
                same = held.startswith(compiled, at)
                if not same:
                    break
                at += len(compiled)
                # Apple's archives pad each member to eight bytes with newlines, which no object
                # begins with.
                while held.startswith(b"\n", at):
                    at += 1
        if not same:
            sys.exit(f"{library} was not packaged from {self.desktop_build_dir}; package it again")

    def third_party_in(self, objects: list[Path]) -> dict[str, str]:
        """The third-party libraries `objects` were compiled from, by the name of each one's
        directory, each with a file of it that was read: from the objects' own paths, and from
        every file read to compile them, as the build recorded it. The build records nothing read
        from the system's header directories, which libc++'s are to it."""
        found: dict[str, str] = {}

        def note(path: str) -> None:
            for name in THIRD_PARTY.findall(path):
                found.setdefault(name, path)

        recorded = subprocess.run(
            [str(self.siso), "query", "deps", "-C", str(self.desktop_build_dir)],
            cwd=self.src,
            env=self.env(),
            capture_output=True,
            text=True,
            check=True,
        )
        read: dict[str, list[str]] = {}
        files: list[str] = []
        for line in recorded.stdout.splitlines():
            # `<object>: #deps <count>, deps mtime <time> (VALID)`, then each file, indented.
            header = re.fullmatch(r"(\S+): #deps \d+, .*\((\w+)\)", line)
            if header is not None:
                files = []
                if header.group(2) == "VALID":
                    read[header.group(1)] = files
            elif line.strip():
                files.append(line.strip())
        for built in objects:
            name = built.relative_to(self.desktop_build_dir).as_posix()
            note(name)
            if name in read:
                files = read[name]
            else:
                # What nasm assembles is an action to the build, whose record of what it read stays
                # a file beside the object.
                beside = built.with_name(f"{built.name}.d")
                if not beside.exists():
                    sys.exit(f"the build kept no record of what it read for {name}; build again")
                files = beside.read_text().split()
            for path in files:
                note(path)
        return found

    def generated_notices(self) -> dict[str, str]:
        """The licences WebRTC's own generator gives for the desktop's targets, by library."""
        with tempfile.TemporaryDirectory(dir=self.out) as scratch:
            self.run(
                [
                    "python3",
                    str(self.src / "tools_webrtc" / "libs" / "generate_licenses.py"),
                    *(f"--target={full_label(target)}" for target in self.desktop_targets),
                    scratch,
                    str(self.desktop_build_dir),
                ],
                self.src,
            )
            written = (Path(scratch) / "LICENSE.md").read_text()
        # `# <library>`, then its text escaped for HTML between fences.
        sections = re.findall(r"^# (\S+)\n```\n(.*?)\n```\n\n", written, re.MULTILINE | re.DOTALL)
        rebuilt = "".join(f"# {name}\n```\n{text}\n```\n\n" for name, text in sections)
        if rebuilt != written:
            sys.exit("generate_licenses.py's list does not read as it did; see generated_notices")
        return {name: html.unescape(text) for name, text in sections}

    def write_notices(self, added: list[Path]) -> None:
        """Writes the licence of every library in the packaged archive beside it: what WebRTC's
        generator names, and of `FURTHER_NOTICES` what the archive holds. The archive is checked
        to be this build's, and every third-party directory its objects were compiled from to be
        named."""
        objects = [*self.library_objects(), *added]
        self.check_members(self.desktop_artifact / "lib" / "libwebrtc.a", objects)
        notices = self.generated_notices()
        for name, example in sorted(self.third_party_in(objects).items()):
            if name in notices:
                continue
            if name not in FURTHER_NOTICES:
                sys.exit(
                    f"the library holds {name} ({example}), whose licence neither WebRTC's "
                    "generator nor FURTHER_NOTICES names"
                )
            notices[name] = (self.src / FURTHER_NOTICES[name]).read_text()
        written = self.desktop_artifact / NOTICES
        written.write_text(
            json.dumps(
                {
                    "milestone": WEBRTC_MILESTONE,
                    "libraries": [
                        {"name": name, "text": text} for name, text in sorted(notices.items())
                    ],
                },
                indent=2,
            )
            + "\n"
        )
        print(f"wrote the notices of {len(notices)} libraries to {written}")

    def do_notices(self) -> None:
        """Writes the notices of a library packaged already, from the build it was packaged from."""
        if not (self.desktop_artifact / "lib" / "libwebrtc.a").exists():
            sys.exit(f"no library at {self.desktop_artifact}; package it first")
        added, _ = self.added_labels()
        self.write_notices(self.added_objects(added))

    def status(self) -> None:
        print(f"platform: {self.platform}")
        print(f"pinned:   {WEBRTC_MILESTONE}, refs/branch-heads/{WEBRTC_BRANCH}")
        head = self.commit_of("HEAD")
        if head is None:
            print(f"checkout: none at {self.src}")
        elif self.on_pinned_branch():
            print(f"checkout: {self.src}, at the pinned branch")
        else:
            print(f"checkout: {self.src}, at {head[:12]}, not the pinned branch")
        if self.desktop is not None:
            artifact = self.desktop_artifact
        else:
            artifact = {
                "ios": self.out / "WebRTC.xcframework",
                "android": self.out / "libwebrtc.aar",
            }[self.platform]
        if artifact.exists():
            built = time.strftime("%Y-%m-%d %H:%M", time.localtime(artifact.stat().st_mtime))
            print(f"artifact: {artifact} (built {built})")
        else:
            print(f"artifact: none at {artifact}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument(
        "--root", type=Path, default=Path.home() / "webrtc-build", help="where the checkout lives"
    )
    parser.add_argument(
        "--out",
        type=Path,
        default=Path(__file__).resolve().parent.parent / "target" / "webrtc",
        help="where the built artifact is copied",
    )
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("checkout")
    build = commands.add_parser("build")
    build.add_argument("--jobs", type=int, help="compile jobs at once; the machine's cores otherwise")
    build.add_argument(
        "--platform",
        choices=["android", "ios", *DESKTOPS],
        help="what to build: this machine's phone platform unless a desktop's library",
    )
    package = commands.add_parser("package")
    package.add_argument("--platform", choices=["android", *DESKTOPS])
    notices = commands.add_parser("notices")
    notices.add_argument("--platform", choices=[*DESKTOPS], required=True)
    status = commands.add_parser("status")
    status.add_argument("--platform", choices=["android", "ios", *DESKTOPS])
    args = parser.parse_args()
    build = Build(args.root, args.out, getattr(args, "platform", None))
    try:
        if args.command == "checkout":
            build.do_checkout()
        elif args.command == "build":
            build.do_build(args.jobs)
        elif args.command == "package":
            if build.desktop is not None:
                build.package_desktop()
            elif build.platform == "android":
                build.package_android()
            else:
                sys.exit("package: the iOS framework is packed by Google's build")
        elif args.command == "notices":
            build.do_notices()
        else:
            build.status()
    except subprocess.CalledProcessError as error:
        sys.exit(f"failed: {' '.join(error.cmd)} exited {error.returncode}")


if __name__ == "__main__":
    main()
