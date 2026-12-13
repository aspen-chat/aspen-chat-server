# Builds for other machines

Every server binary that leaves the machine it was built on is a baseline build. Ultra Lite's
packages and the container images are made from them. How each build reaches people is in
[Distribution](distribution.md).

## Baseline builds

Servers that run elsewhere, on x86-64 or 64-bit ARM (a Raspberry Pi 5, say), are built on an x86-64
Linux machine:

```
scripts/baseline_build.py --arch x86_64    # or --arch aarch64
```

A binary built against this machine's libraries needs at least their versions wherever it runs, so a
rolling-release workstation's builds refuse to start on a long-term release (its OpenSSL's soname,
its glibc's symbols).

The script fetches a Debian 12 sysroot for the architecture (glibc 2.36 and OpenSSL 3, so the
binaries run on Debian 12, Ubuntu 24.04, Raspberry Pi OS Bookworm, and newer) into
`target/cross/<arch>-bookworm/`, compiles everything with the clang and lld already installed (the
Rust code and the crates' C: ring, aws-lc, jemalloc, and libwebp) into a target directory there of
its own, and checks the result: the architecture, no glibc symbol newer than the sysroot's, no
shared library but the C runtime, `libssl3`, and `libpq5`, and each binary starting against the
sysroot's own libraries, through its loader on x86-64 and under Debian's user-mode emulator, which
it also unpacks there, on ARM. It needs no root. It tells the API server the commit it builds
(`ASPEN_BUILD_COMMIT` and `ASPEN_BUILD_MODIFIED`, from git unless already set), which
`/api/v1/meta/version` names.

- `scripts/baseline_build.py --arch ARCH out` names the directory the binaries land in; where they
  run they need only `libssl3` and `libpq5`, and the voice server neither.
- `eval "$(scripts/baseline_build.py --arch ARCH env)"` sets up a shell to run cargo for the target
  by hand.
- Every ARM build sets `JEMALLOC_SYS_WITH_LG_PAGE=16`: jemalloc fixes its page size when compiled, a
  Raspberry Pi 5 boots a 16 KiB-page kernel by default, and a jemalloc built for 4 KiB pages aborts
  at startup there, while 64 KiB pages serve every smaller kernel page size.

## Ultra Lite packages

`scripts/package_ul.py --arch ARCH` makes Ultra Lite as it is released, one file in
`target/ul/<arch>/aspen-ul`: the baseline build of `aspen-ul` with its runtime appended, the bundled
PostgreSQL (built from source against the same sysroot once per version, into `target/ul/<arch>/`;
`--postgres-version` bundles another), the built web client, and the SVG renderer with the fonts
`scripts/svg_fonts.py` builds into `target/svg-fonts/`.

- `--binary` packs a binary already built, a debug one for development, with the `aspen-svg-render`
  beside it; it also needs `make`, `patchelf`, and `zstd` (see
  [Ultra Lite](../architecture/ul/index.md)).
- `--postgres-only` builds the PostgreSQL alone and prints where it is, which a build of `aspen-ul`
  runs with `--runtime` (a directory holding it as `pgsql/`, a web client as `web-client/`, and the
  renderer and its fonts as `svg-render/`).

[Checks](checks.md#ultra-lite) says how a package is checked.

## Container images

```
docker build -f deploy/docker/Dockerfile --target api -t aspen-api .
docker build -f deploy/docker/Dockerfile --target voice -t aspen-voice .
```

`api` holds `aspen-chat-server`, `aspen-migrate`, the web client, `aspen-svg-render` and its fonts,
and `curl`, and no ffmpeg; `voice` holds `voice_server` and `curl`. Both read their configuration
from `/etc/aspen`. CI publishes them ([CI](ci.md#other-workflows)).

## A deployment described in files

`deploy/aws/` is an OpenTofu configuration for a whole deployment on AWS, a prototype that has been
planned (`tofu test`, which needs no account) and never applied. It writes `aspen.toml`,
`voice_server.toml`, and NATS's configuration from `deploy/templates/`, which hold only `${name}`
placeholders. `deploy/aws/migrate.py` moves an Ultra Lite deployment there, its database restored
from its export's dump and its files uploaded by `storage import`. What must change with them is in
`AGENTS.md`, under Docs and files that change with the code. A whole deployment on one machine is
Ultra Lite ([Ultra Lite](../architecture/ul/index.md)). See `deploy/README.md`, and the
[design notes](../architecture/operations/deploying-from-files-design-notes.md) for why it is the
way it is.
