# Building and running

A development deployment on this machine: its services, its database, the web client, and the API
server. [Configuration for developers](configuration.md) says how the server reads its settings,
[Checks](checks.md) the scripts that check a running deployment, and
[Builds for other machines](builds-for-other-machines.md) how binaries, packages, and images that
leave this machine are made.

## 1. The services

```
docker-compose up -d
```

This starts PostgreSQL (port 5432), NATS with JetStream (4222), Valkey (6379), SeaweedFS as the
object storage (its S3 API on 8333), and Mailpit, which catches the mail a development server sends
(`[email] smtp_url = "smtp://localhost:1025"`, inbox at http://localhost:8025). Every service
listens on this machine alone; `ASPEN_DEV_BIND=0.0.0.0` exposes them, for trying the apps from a
phone on a network you trust. The `caddy` service, started only with `--profile https`, puts TLS in
front of a deployment here for other devices to reach ([HTTPS in development](local-https.md)).

The passwords and keys in `docker-compose.yaml` are public. A server at a public `https` address
refuses its storage key pair.

## 2. Migrations

```
cargo run -p aspen-migrate -- up
```

The connection string is resolved from `--database-url`, then `DATABASE_URL`, then `database_url` in
`aspen.toml` (the same file the server reads). After any schema-changing migration, regenerate
`server/schema/src/schema.rs`:

```
cd server/schema && diesel print-schema > src/schema.rs
```

CI checks `schema.rs` against what the Diesel CLI makes of its migrated database, with the release
its `rust-test` job installs
(`cargo install diesel_cli --version <that release> --no-default-features --features postgres`), so
print it with that one. CI also checks that every migration's down undoes its up
([Checks](checks.md#migrations)).

`cargo run -p aspen-migrate -- new <slug>` scaffolds a migration;
[Adding an entity](adding-an-entity.md) walks through it.

A database previously managed by Diesel's migration runner is upgraded once with
`cargo run -p aspen-migrate -- import-diesel`, which copies `__diesel_schema_migrations` history
into `__aspen_migrations` (mapping each Diesel `version` to the registry ID with the matching
`YYYYMMDDHHMMSS` prefix, preserving `run_on`) and drops the Diesel bookkeeping table. It refuses to
run if `__aspen_migrations` is already populated or if any Diesel row can't be mapped to a registry
entry.

## 3. The web client and the server

```
(cd client && pnpm install && pnpm build)
cargo run -- --no-https --port 8000
```

That serves plain HTTP for the Vite dev server to proxy to (`public_url` is `http://localhost:5173`,
which proxies the server's own paths to it). A server refuses to start without either `--no-https`
or a certificate (`--cert` and `--key`), and refuses an `http` `public_url` anywhere but this
machine. To reach a development deployment from another device, or to work on anything TLS changes,
serve it over HTTPS with a certificate from the development authority:
[HTTPS in development](local-https.md) says how, and how to trust that authority on each platform.

A deployment is one origin: each API server serves the web client too (`api::web_client`; see
[The web client](../architecture/web-client/index.md)), and refuses to start without a built one,
unless it is a private worker (`--private-worker`; see [Command line](cli.md)).

## 4. The schemas

```
cargo run -- --gen-openapi-schema
```

This writes `openapi.yaml`, `event_schema.json`, and `federation_schema.json` (what deployments
exchange; see [Federation](../architecture/federation/index.md)) to the working directory and then
exits. The voice server's `--gen-signal-schema` writes `voice_signal_schema.json` the same way, and
the mobile call engine's `cargo run -p voice_client --bin call-bridge-schema` writes
`call_bridge_schema.json` (the snapshot the apps' web views read of it,
`voice_client::state::CallState`).

All of them are gitignored. The client's code generator reads them from the repository root and can
get them itself: from CI's `schemas` artifact, through a signed-in GitHub CLI, when the Rust code is
as it was at a commit CI built, and otherwise by running the generators, and records which servers'
code they describe (`schemas_fingerprint.json`), so the client's scripts stop on schemas a pull or
an edit left stale. `client/AGENTS.md`, under The server contract is generated, says which of its
commands to run when.

Every API server also serves each of them, made by the same functions from its own build, under
`/api/v1/meta`, beside `version` (the commit it was built from, which `ASPEN_BUILD_COMMIT` and
`ASPEN_BUILD_MODIFIED` name as it is compiled) and `file_index.json`; see
[What a deployment says of itself](../architecture/meta.md).

## Two deployments that federate

```
scripts/dev_federation.py up      # then: check, down [--drop]
```

It issues certificates from the development authority (`scripts/dev_ca.py`) for `alpha.localhost`
and `beta.localhost` (names under `localhost` resolve to loopback without configuration), and starts
the debug builds as `alpha.localhost:8443` and `beta.localhost:8444` over real TLS, each a detached
`stack.Stack` (the deployment the checks run, left running and found again by the pids it records)
with a database, NATS, and Valkey of its own and gates given with `settings set`, each trusting the
authority for calls to the other through `[federation.development]`, and each serving the built web
client, or a stand-in when there is none (`scripts/web_client.py`). `check` drives federation
between them through the API and the terminal. Everything else it makes is under
`target/dev-federation/`; trust `target/dev-ca/ca.pem` to reach the deployments from a browser.

## Watching async tasks with tokio-console

[tokio-console](https://github.com/tokio-rs/console) shows each of the API server's tasks' busy and
idle time, how often it is woken, and which have waited longest, for finding what a slow request or
a stalled stream is waiting on:

```
RUSTFLAGS="--cfg tokio_unstable" cargo build --release -p aspen-chat-server --features console --target-dir target/console
cargo install --locked tokio-console && tokio-console
```

The `console` feature serves the instrumentation on `127.0.0.1:6669` (`TOKIO_CONSOLE_BIND` moves it;
keep it on loopback, like the metrics). Tokio compiles that instrumentation only under
`--cfg tokio_unstable`, which the feature refuses to build without and which no other build sets; a
target directory of its own keeps the flag from rebuilding the usual one. `ASPEN_LOG` filters the
log output alone, not what the console reads.

## Sharing compiles between worktrees with sccache

[sccache](https://github.com/mozilla/sccache) is optional:

```
sudo pacman -S sccache    # or: cargo install --locked sccache
```

Name it as Cargo's rustc wrapper in that machine's own `~/.cargo/config.toml`:

```toml
[build]
rustc-wrapper = "sccache"
```

The repository names no wrapper: a project's Cargo configuration overrides the user's and cannot
differ by platform, so a wrapper named there would have to be installed, and runnable, on every
machine that builds it, Windows among them.

Each worktree keeps a target directory of its own, and a compile the cache holds is fetched rather
than run again. Most of a cold build's work is C (aws-lc, ring, jemalloc, and libwebp, which the
`cc` crate sends through a rustc wrapper named `sccache` as well), and those hit in any worktree. A
Rust dependency hits in another worktree only when sccache's server was started with
`SCCACHE_BASEDIRS` naming both worktrees' roots (separated by `:`; `sccache --stop-server` makes the
next build start it afresh) and both builds give `CARGO_TARGET_DIR` the same value or none, since
its value is part of the cache key. The workspace's own crates (Cargo compiles them incrementally),
proc-macro crates, and linking are never cached, so sccache shortens a worktree's first build, not
rebuilds after an edit. The cache is `~/.cache/sccache`, 10 GiB unless `SCCACHE_CACHE_SIZE` says
otherwise, of which a debug build of the servers takes about 2 GiB; `sccache --show-stats` counts
its hits.
