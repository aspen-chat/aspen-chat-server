#!/usr/bin/env python3
"""Builds the GPUI client's Android app: `libaspen_android.so` for each ABI asked for, by
cargo-ndk, then the APK around it, by the Gradle project in `project/`.

    python3 client/gpui/android/build.py [--release] [--abi x86_64] [--abi arm64-v8a]

The APK is written to `project/app/build/outputs/apk/<debug|release>/`. A debug build keeps line
tables only, so the library stays small enough to install (full debug information makes it
nearly a gigabyte); a release build is unsigned until signing is set up.

Needs the Android SDK (`ANDROID_HOME`, else `~/Android/Sdk`) with the NDK whose version
`NDK_VERSION` names, cargo-ndk (`cargo install cargo-ndk`), a JDK 17 or later, and the Rust
targets `rust-toolchain.toml` lists. `CARGO_TARGET_DIR` is honoured, as cargo honours it.
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

ANDROID = Path(__file__).resolve().parent
WORKSPACE = ANDROID.parent
PROJECT = ANDROID / "project"
# The NDK the app is built with, which CI installs after asking for it with `--ndk-version`.
NDK_VERSION = "29.0.14206865"
# The oldest Android the app runs on: `minSdk` in `project/app/build.gradle.kts`.
MIN_SDK = 26
ABIS = ("x86_64", "arm64-v8a")
# The Rust target each ABI is built for.
RUST_TARGETS = {"x86_64": "x86_64-linux-android", "arm64-v8a": "aarch64-linux-android"}


def verifier_version(target: str) -> str:
    """The version of `rustls-platform-verifier-android` that `aspen-android` links for `target`:
    the release of the Kotlin half of the TLS verifier the APK must carry, which the two must
    agree on."""
    metadata = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--filter-platform", target],
            cwd=WORKSPACE,
            capture_output=True,
            text=True,
            check=True,
        ).stdout
    )
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    roots = [id for id, package in packages.items() if package["name"] == "aspen-android"]
    linked, seen = set(), set(roots)
    while roots:
        for dep in nodes[roots.pop()]["deps"]:
            normal = any(kind["kind"] is None for kind in dep["dep_kinds"])
            if dep["pkg"] in seen or not normal:
                continue
            seen.add(dep["pkg"])
            roots.append(dep["pkg"])
            if packages[dep["pkg"]]["name"] == "rustls-platform-verifier-android":
                linked.add(packages[dep["pkg"]]["version"])
    if len(linked) != 1:
        sys.exit(f"aspen-android links rustls-platform-verifier-android {sorted(linked)}: want one")
    return linked.pop()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--release", action="store_true")
    parser.add_argument(
        "--abi",
        action="append",
        choices=ABIS,
        help="an ABI to build for (repeatable); every one when none is given",
    )
    parser.add_argument(
        "--ndk-version",
        action="store_true",
        help="print the version of the NDK the build needs, and build nothing",
    )
    args = parser.parse_args()
    if args.ndk_version:
        print(NDK_VERSION)
        return
    abis = args.abi or list(ABIS)

    sdk = Path(os.environ.get("ANDROID_HOME", Path.home() / "Android" / "Sdk"))
    ndk = sdk / "ndk" / NDK_VERSION
    if not ndk.is_dir():
        sys.exit(f"{ndk} is not there: install NDK {NDK_VERSION} with the SDK manager")
    if shutil.which("cargo-ndk") is None:
        sys.exit("cargo-ndk is not on PATH: cargo install cargo-ndk")
    env = dict(os.environ, ANDROID_HOME=str(sdk), ANDROID_NDK_HOME=str(ndk))
    if not args.release:
        env.setdefault("CARGO_PROFILE_DEV_DEBUG", "line-tables-only")

    jni_libs = PROJECT / "app" / "build" / "rust" / "jniLibs"
    shutil.rmtree(jni_libs, ignore_errors=True)
    build = ["cargo", "ndk", "--platform", str(MIN_SDK), "--output-dir", str(jni_libs)]
    for abi in abis:
        build += ["--target", abi]
    build += ["build", "-p", "aspen-android"]
    if args.release:
        build.append("--release")
    else:
        # wgpu names every object for debuggers when `wgpu-types` has debug assertions
        # (`InstanceFlags::from_build_config`), and the emulator's Vulkan driver (`vulkan.ranchu`)
        # crashes in `vkSetDebugUtilsObjectNameEXT`. Android has no validation layer for those
        # names to feed anyway.
        build += ["--config", "profile.dev.package.wgpu-types.debug-assertions=false"]
    subprocess.run(build, cwd=WORKSPACE, env=env, check=True)

    task = "assembleRelease" if args.release else "assembleDebug"
    verifier = verifier_version(RUST_TARGETS[abis[0]])
    subprocess.run(
        ["./gradlew", "--console=plain", f"-PverifierVersion={verifier}", f":app:{task}"],
        cwd=PROJECT,
        env=env,
        check=True,
    )


if __name__ == "__main__":
    main()
