# Where the GPUI desktop app's Linux packages are built, by `package.py` on a development machine and
# in CI alike: Debian 12, so the binaries ask no more of the C library (glibc 2.36) than the
# servers' baseline builds do (`scripts/baseline_build.py`), and run on Debian 12, Ubuntu 24.04,
# Fedora 37, and newer. The image holds the tools and the development files alone; the checkout,
# Cargo's registry, CEF, and the WebRTC library are mounted when it runs, and it runs as the
# caller's own user, so what it writes is theirs.
FROM debian:bookworm

# The toolchain `client/gpui/rust-toolchain.toml` pins, which `package.py` reads and passes in.
ARG RUST_TOOLCHAIN
# The release of LLVM whose clang compiles the WebRTC shim and CEF's wrapper and whose lld links:
# the shim is compiled against Chromium's libc++, which supports Clang 21 and later
# (`__configuration/compiler.h` in the WebRTC library's headers), and WebRTC's objects carry
# compact relocations (CREL), which Debian 12's GNU ld cannot read.
ARG LLVM=22

# What the build compiles against, by who needs it:
# - GPUI's Linux platform: fontconfig, FreeType, and xkbcommon with its X11 half.
# - The WebRTC shim (`client/gpui/webrtc/build.rs`): X11, GIO, GBM, and DRM.
# - The capture helper: PipeWire and Opus, read by bindgen through libclang.
# - CEF's wrapper: CMake and Ninja. The browser helper links libcef.so, whose own libraries are
#   installed so the helper's libraries resolve when dpkg-shlibdeps reads them.
# - The packages: dpkg-dev (dpkg-deb, dpkg-shlibdeps), rpm (rpmbuild), and cpio, which
#   `check.py` unpacks an rpm with (its validators are the layer below).
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl gnupg git python3 \
        pkg-config make cmake ninja-build dpkg-dev fakeroot rpm cpio file xz-utils \
        libc6-dev libfontconfig-dev libfreetype-dev libxkbcommon-dev libxkbcommon-x11-dev \
        libx11-dev libx11-xcb-dev libxcb1-dev libwayland-dev libglib2.0-dev libgbm-dev \
        libdrm-dev libpipewire-0.3-dev libopus-dev \
        libnss3 libnspr4 libatk1.0-0 libatk-bridge2.0-0 libcups2 libxcomposite1 libxdamage1 \
        libxfixes3 libxrandr2 libpango-1.0-0 libcairo2 libasound2 libdbus-1-3 libexpat1 \
        libxext6 libxshmfence1 libudev1 \
    && curl -fsSL https://apt.llvm.org/llvm-snapshot.gpg.key \
        | gpg --dearmor -o /usr/share/keyrings/apt.llvm.org.gpg \
    && echo "deb [signed-by=/usr/share/keyrings/apt.llvm.org.gpg] https://apt.llvm.org/bookworm/ llvm-toolchain-bookworm-${LLVM} main" \
        > /etc/apt/sources.list.d/llvm.list \
    && apt-get update \
    && apt-get install -y --no-install-recommends clang-${LLVM} lld-${LLVM} libclang-${LLVM}-dev \
    && rm -rf /var/lib/apt/lists/* \
    && for tool in clang clang++; do ln -s /usr/bin/${tool}-${LLVM} /usr/local/bin/${tool}; done

# What `check.py` validates the desktop entry and the AppStream metadata with.
RUN apt-get update \
    && apt-get install -y --no-install-recommends desktop-file-utils appstream \
    && rm -rf /var/lib/apt/lists/*

# rustup's toolchain lives in the image, readable by whoever runs it; Cargo's home, with its
# registry, is the caller's, mounted at run time (`CARGO_HOME`). `RUSTUP_TOOLCHAIN` names the
# toolchain over `rust-toolchain.toml`, whose other targets (the web's, the phones') rustup would
# otherwise try to add.
ENV RUSTUP_HOME=/opt/rustup \
    RUSTUP_TOOLCHAIN=${RUST_TOOLCHAIN} \
    PATH=/opt/rustup-bin:$PATH \
    LIBCLANG_PATH=/usr/lib/llvm-${LLVM}/lib \
    CC=clang-${LLVM} \
    CXX=clang++-${LLVM} \
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=clang-${LLVM} \
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-fuse-ld=lld-${LLVM}"
RUN curl -fsSL https://sh.rustup.rs \
        | CARGO_HOME=/opt/rustup-cargo sh -s -- -y --no-modify-path --profile minimal \
            --default-toolchain "${RUST_TOOLCHAIN}" \
    && mkdir /opt/rustup-bin \
    && for tool in rustup cargo rustc; do ln -s /opt/rustup-cargo/bin/${tool} /opt/rustup-bin/${tool}; done \
    && chmod -R a+rX /opt/rustup /opt/rustup-cargo
