# What a deployment says of itself: design notes

Why [`/meta`](meta.md) is the way it is.

## Made in the process, not added to the binary after it is built

The documents could have been written by the generators after compiling and added to the binary
afterwards, in an ELF section `objcopy` adds or a trailer like the one Ultra Lite's runtime rides
in. Every one of them is a function of types the API server can link, so it makes them itself
instead:

- No build path can leave them out or pair a binary with another build's documents. Added
  afterwards, every way a server is built (`cargo build`, the images, the baseline build, Ultra
  Lite's package, CI) would need the extra step, and a binary that missed it would serve nothing.
- A cross-built binary would have to be run, under an emulator, to write its own schemas, or the
  API crates compiled a second time for the host.
- Rewriting an ELF file drops what is appended after it, so the order against Ultra Lite's trailer
  would have mattered, and `strip` and other tools would have had to keep the section.

The one thing a binary cannot know of itself is the commit it was built from. That is read as it is
compiled, by `option_env!` in the binary's own crate, so another commit recompiles only that crate.
Stamping it afterwards would have kept builds of different commits byte-identical, which nothing in
Aspen relies on.

## The API server depends on `voice_client`

`call_bridge_schema.json` is `voice_client::state::CallState`'s schema. `CallState` holds types of
the engine (`TrackId`, `SoundCue`) and carries uniffi's derives, so its schema cannot be made
without the crate, and moving the snapshot's types into a crate without uniffi would have meant a
second copy of each for the bindings. The API server depends on the crate instead.

Cargo builds every crate type a library declares for each crate that depends on it, so with
`crate-type = ["lib", "cdylib", "staticlib"]` every server build, the cross and image builds
included, would also have made the phone engine's shared and static libraries. The crate declares
only `lib`, and each build that needs another asks for it by name with
`cargo rustc --lib --crate-type`, as the apps' `call_engine.py` scripts, the bindings generator,
and the Swift check do. The server compiles the engine and uniffi's runtime crates as
plain libraries, which its binary links only what it calls of. Putting uniffi behind a feature the server turns off
would have spared that at the cost of a `cfg_attr` on every derive and export in the engine.

## `no-cache` with an `ETag`, not a lifetime

A document never changes for as long as one server runs, which suggests a long `max-age`. But a
deployment's API servers stand behind one address, and during an upgrade servers of two versions
answer side by side: a cache that kept one server's `openapi.yaml` for an hour would answer it for
the other. Revalidating every time costs a request and a `304` without a body, and is always
right. The tag is the SHA-256 that `file_index.json` lists, so a tool holding the index knows
which documents changed without asking for them.

## Open to anyone, with no device credential

Device credentials hold back requests made without a session from multiplying, by the work of a
puzzle. These answers are made once and cost the server nothing beyond sending them, and the tools
that read them, code generators and monitoring among them, are not Aspen clients. Nothing in them
is secret: they are what Aspen's source says, and a commit names that source. The per-address
bucket bounds what one address can take, at about a MiB for every schema.

## Paths and names

The documents live under `/api/v1`, beside everything else the API answers, so they share its
version, limits, and headers, and so `openapi.yaml` describes its own route. Their names are the
files the generators write, so a tool can fetch them into the places the client's code generator
reads from without renaming. `version` is not a file any generator writes, so it has no
extension; it is JSON, like the index.
