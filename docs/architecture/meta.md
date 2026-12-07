# What a deployment says of itself

Every API server serves, under `/api/v1/meta`, the documents that describe its interfaces and the
build it came from (`api::meta`). Anyone may read them, without a session or a device credential.
The operator guide lists them for operators
([What the server says of itself](../operators/installing/4-api-server.md#what-the-server-says-of-itself));
the reasons for how they are made are in [the design notes](meta-design-notes.md).

| Path                       | Media type                | Made by                                                        |
| -------------------------- | ------------------------- | -------------------------------------------------------------- |
| `openapi.yaml`             | `application/yaml`        | `api::schema::openapi_yaml`, from `api::openapi()`             |
| `event_schema.json`        | `application/schema+json` | `api::schema::event_schema` (`EventStreamProtocol`)            |
| `federation_schema.json`   | `application/schema+json` | `api::schema::federation_schema` (`FederationProtocol`)        |
| `voice_signal_schema.json` | `application/schema+json` | `voice_protocol::signal::VoiceSignalProtocol::schema_document` |
| `call_bridge_schema.json`  | `application/schema+json` | `voice_client::state::CallState::schema_document`              |
| `version`                  | `application/json`        | `app::VERSION` and the binary's [`Build`](#the-build)          |
| `file_index.json`          | `application/json`        | the six above, each with its media type and SHA-256            |

Each schema is made by the one function that also writes its file for the client's code generator
(`--gen-openapi-schema`, `voice_server --gen-signal-schema`, `call-bridge-schema`), so what a server
serves is byte for byte what those write from the same source.

## Made once, at startup

`serve_context` makes every document once (`Meta::new`), for a server that takes requests, and hands
them to the handlers as an `Extension` on the API's routes. Together they are about a MiB, held for
as long as the server runs; a private worker makes none. Because they are made from the types
compiled into the binary, a server can never serve another build's documents, and a development
build serves them as a release does.

`file_index.json` is made last, from what was made: `entries` lists each other document in the order
of `meta::Listed`, as `{path, mediaType, sha256}`, with `path` relative to the index's own URL. Each
entry is an object so that what a document is described by can grow without breaking its readers.

## The build

`version` names Aspen's version (`app::VERSION`, the one the federation document and the fleet's
heartbeats give), the commit the binary was built from, and whether that checkout had changes of its
own. The commit comes from `ASPEN_BUILD_COMMIT` and `ASPEN_BUILD_MODIFIED` as the binary was
compiled, read by `api::build!`, a macro each binary expands in its own crate (`server/src/main.rs`,
`server/ul/src/main.rs`) and passes to `api::start` or `start_with`. `option_env!` makes Cargo
recompile the crate that reads a variable when it changes, so building for another commit recompiles
only the binary's last crate. A build not told one names `null`, as `cargo run` does; an empty
commit is none and only `true` is modified, as the web client's build reads the same variables
(`client/packages/app/attributions/plugin.ts`).

Who tells it: `scripts/baseline_build.py` (and so `scripts/package_ul.py`) reads git as the web
client's build does, `git rev-parse --short=12 HEAD` and
`git status --porcelain --untracked-files=no`, unless the caller set the variables;
`deploy/docker/Dockerfile` passes its `ASPEN_COMMIT` and `ASPEN_MODIFIED` build arguments to both
the servers' build and the web client's, and `.github/workflows/images.yml` gives both images the
same commit, since they share the build stage.

## Caching

Each answer carries its SHA-256 as a strong `ETag` and `Cache-Control: no-cache`, which the API's
`no-store` layer leaves alone. A request whose `If-None-Match` names it (RFC 9110's weak comparison:
`*`, or a list holding the tag with or without `W/`) is answered `304` with no body; a field that
does not parse matches nothing, so the request is answered in full. `no-cache` rather than a
lifetime because API servers of two versions answer side by side while a deployment is upgraded,
each with its own documents, and a cache must not keep one server's answer for the other's.

## Limits

All seven need no device credential (`[rate_limits] device_exempt`): they are made once and cost
nothing to answer, and the tools that read them (code generators, monitoring, other deployments'
tooling) are not Aspen clients and have no puzzle to solve. They share one bucket of their own, 120
a minute from one address in bursts of 60 (`[rate_limits.groups.meta]`), since a fetch of every
schema is about a MiB. No session is read, so they count by address alone.

## Who sees it

Nothing here depends on who asks: every caller is answered the same documents, all of them what
Aspen's source says, and the commit. No permission decides them, so none is lost or gained; nothing
reaches the event stream, push, the voice server, or the client's store, and no change to access
touches them. They change only when a server restarts on another build, which a client reading them
learns from the `ETag`. For that reason `scripts/check_permissions.py` has no scenario for them;
`scripts/smoke_servers.py` reads each one without a session or device credential, checks it against
the index's media type and SHA-256 and its `ETag`, and checks that its own `ETag` is answered `304`.
