# Ultra Lite

`aspen-ul` (`server/ul/`) is a whole deployment in one program on one machine, for a community that
needs no more than one server: it supervises the bundled PostgreSQL, holds the bus and the
short-lived store in its own memory, keeps the files in its data directory, and runs the voice
server inside itself. It shares every line of the API and voice servers' code with
`aspen-chat-server` and `voice_server`; only what they reach differs. It cannot be scaled, made
redundant, or highly available. A deployment that outgrows it moves to the full one.

## What runs

| Part                    | In Ultra Lite                                                                                                            | In the full deployment        |
| ----------------------- | ------------------------------------------------------------------------------------------------------------------------ | ----------------------------- |
| Database                | The bundled PostgreSQL, a child process, over a Unix socket in `run/` alone (`postgres.rs`)                              | PostgreSQL, wherever it is    |
| Bus                     | `aspen_bus::Bus::Memory`, in the process                                                                                 | NATS JetStream                |
| Short-lived store       | `aspen_ephemeral::Ephemeral::Memory`, in the process                                                                     | Valkey                        |
| Files                   | `MediaStore::Directory`, in `media/`, served at their own origin (`api::media`), or S3 when `[server.media.s3]` gives it | S3 and its read path          |
| Voice server            | `voice_server::VoiceServer` in the process, its routes under `/voice-server` on the deployment's own port (`with_voice`) | `voice_server` processes      |
| API server and listener | `api::start_with` and `aspen_chat_server::serve`, as `aspen-chat-server` runs them                                       | `aspen-chat-server` processes |

The API server is given its configuration and backends (`app::context::Backends::InProcess`) rather
than reading `aspen.toml` and connecting: UL writes the settings it derives as TOML and lays
`aspen-ul.toml`'s `[server]` over them (`aspen_config::load_config_sources`), so they are checked as
a file's would be. `nats_url`, `nats_auth_token`, and `valkey_url`, which a server reaching those
services needs, are given addresses under `.invalid` that are never read.

Metrics are off unless `[server.metrics]` turns them on, and then the API server's exporter serves
the whole process's: the voice server records into the same global recorder, and its samplers
(`VoiceServer::spawn_metrics_samplers`) are started with it, so one endpoint holds both servers'
figures.

The voice server reports over the same bus, at an inbox under its own prefix
(`voice_protocol::control::inbox_prefix`), so the API server answers its join-token key request
exactly as it answers one from a voice server elsewhere. It is registered as the voice server named
`aspen-ul`, made on first start and moved to the deployment's address on any start that finds it
elsewhere.

## The data directory

Everything the deployment keeps is in the directory `--data` names:

| Path            | What                                                                                          |
| --------------- | --------------------------------------------------------------------------------------------- |
| `aspen-ul.toml` | What the operator says (`config.rs`)                                                          |
| `postgres/18/`  | The cluster, made on first start with every locale category `C.UTF-8` of the builtin provider |
| `media/`        | The files (see [Directory storage](../../operators/configuration/media.md#mediadirectory))    |
| `backups/`      | Dumps made before applying migrations, the newest three, and a backup's staging while it runs |
| `acme/`         | The ACME account, and the certificate and its key, readable by UL's user alone                |
| `logs/`         | PostgreSQL's log                                                                              |
| `run/`          | PostgreSQL's socket and the control socket, readable by UL's user alone                       |
| `runtime/`      | The runtime unpacked from the binary (see below)                                              |

## The runtime

What UL runs beside its own code, the bundled PostgreSQL (`pgsql/`) and the web client
(`web-client/`), is a zstd-compressed tar appended to the binary by `scripts/package_ul.py`
(`bundle.rs`), so `cargo build` needs neither pnpm nor a PostgreSQL build. The binary ends with a
trailer: the archive's SHA-256, its length, and a magic number. On start, UL unpacks the archive
into `runtime/<hash>/` unless that directory is already there, unpacking beside it, checking the
hash, and only then renaming it into place, so a directory by that name always holds the whole
runtime. A damaged binary is refused. `runtime/current` names the runtime started last; when a new
binary replaces it, the one it named is kept beside the new one, for a PostgreSQL major-version
upgrade to run its binaries, and every older one is removed. `--runtime` names a directory to use
instead, for development.

PostgreSQL is built from source against the Debian 12 sysroot `scripts/baseline_build.py` uses,
without OpenSSL, ICU, or readline, with zlib linked in statically, the extensions the migrations
create (`pg_trgm`, `btree_gin`), and only the programs that running, dumping, restoring, and
`pg_upgrade` need. It needs no library but the C runtime and its own `libpq`, which its programs
find through their run path. `aspen-ul` itself is built by `baseline_build.py` like the other
servers, and needs `libssl3`.

## TLS

`[tls] mode` is `off` (plain HTTP, for a proxy on the machine or a deployment at `localhost`),
`files` (a certificate and key the operator keeps), or `acme` (`acme.rs`). With `acme`, UL asks an
ACME authority, Let's Encrypt unless `directory` names another, for one certificate naming
`public_url`'s host and, when it serves its files, `media_url`'s. It answers the authority's
TLS-ALPN-01 validation on the port it serves at (`acme-tls/1` among its ALPN protocols, a
`ResolvesServerCert` answering a validation with its challenge certificate and anything else with
the live certificate), so no other port needs to reach the machine and nothing else stops serving
while it does. Until the first certificate arrives, handshakes are refused. The certificate is
renewed two thirds through its lifetime, and at once when it does not name every name, looked at at
least every twelve hours; a failed issuance is retried after a minute, doubling to six hours, since
authorities limit failed validations.

With TLS on, `redirect_port` (80, or 0 for none) answers plain HTTP (`redirect.rs`): a page with a
permanent redirect to the same path at `public_url`, or at `media_url` for a request naming its
host, whatever else the `Host` says; and anything under `/api` or the voice server's path with `403`
`forbidden`, whose detail says the request crossed the network unencrypted. A client set up with an
`http://` address would follow a redirect and go on working, sending its token in the clear ahead of
every request, where a refusal fails the first time it is tried.

## PostgreSQL's major versions

The cluster lives in `postgres/<major>/`, by the major version the runtime's own
`postgres --version` gives, so a binary packed with another PostgreSQL
(`scripts/package_ul.py --postgres-version`) carries its version with it. A runtime finding only an
older cluster upgrades it (`postgres.rs`): it starts and stops the old cluster with the previous
runtime's binaries, which `runtime/current` kept for this, so a cluster that was not shut down
cleanly is recovered first; makes a new cluster under `postgres/<major>.partial/`; runs
`pg_upgrade --copy` into it, which leaves the old cluster as it was, its log in
`logs/pg_upgrade-<old>-to-<new>/`; writes `postgres/<major>.upgraded-from`, naming the old cluster;
and renames the new one into place. The first start of the new cluster that succeeds removes the old
cluster and the marker, whichever run that is. A cluster newer than the runtime is refused, as is an
older one whose runtime is gone. The settings UL starts PostgreSQL with follow its major version
(`io_workers` up to 18, `io_min_workers` and `io_max_workers` from 19).

## Sizes

What the deployment may use is `memory_mib`, or the machine's memory, or its cgroup's when less. It
sizes:

- the database pool: 6 connections below 2 GiB, 12 from it, since each grows to 13 to 17 MiB of the
  database's memory and keeps it (`postgres::Sizes`);
- PostgreSQL's `shared_buffers` (an eighth, from 64 to 512 MiB), `effective_cache_size`, and
  `maintenance_work_mem`, with `max_connections` the pool and ten more;
- what the bus's streams may reserve and what the short-lived store may hold, each a sixteenth, from
  16 to 256 MiB.

## Starting and stopping

UL refuses to run as root, as PostgreSQL does. It starts PostgreSQL (making its cluster and database
the first time), runs every migration not yet applied, starts the API server, registers and starts
the voice server, and listens. PostgreSQL is asked to stop at once should UL die without stopping it
(`PR_SET_PDEATHSIG`), and UL stops should PostgreSQL stop. Asked to stop, UL ends the servers and
the runtime's tasks first, then stops PostgreSQL, so nothing is left reaching a database that has
gone. The API server stops as `aspen-chat-server` does, closing its event streams as going away
before it returns ([When the server stops](../event-stream.md#when-the-server-stops)).

A restart empties the bus and the short-lived store. What correctness or security needs kept is in
PostgreSQL (`used_once`, `attempt_count`), and the bus's sequences start above any an earlier run
gave, so a client resuming from one reloads rather than resuming into the wrong place.

## Installing

`aspen-ul install`, as root (`setup.rs`), makes the system user `aspen-ul`, its data directory
(`/var/lib/aspen-ul`, mode 0750), copies the binary to `/usr/local/bin/aspen-ul`, and writes a
systemd unit that runs it as that user, with `CAP_NET_BIND_SERVICE` alone (ports 80 and 443) and the
filesystem read-only but for the data directory. The unit stops UL with SIGTERM to UL alone
(`KillMode=mixed`), which stops PostgreSQL itself, and restarts it when it fails; a PostgreSQL that
stops makes UL stop, so the unit restarts both. Run again, `install` replaces the binary and
restarts the deployment, which is how it is upgraded.

Started as root for anything else, UL becomes the user that owns the data directory before any
thread starts, so `sudo aspen-ul <command>` reads and writes as the deployment does; it refuses a
data directory root owns.

`aspen-ul init --domain` writes `aspen-ul.toml`, asking for the domain again (or `--yes`), since it
can never change. `public_url` is always `https://` and the domain alone: people reach the
deployment at 443, whether through a router forwarding it or, with `--tls off`, a proxy on the
machine, which then reaches UL at `--port` on loopback. With `--invite-only` it makes creating an
account take an invite and makes one for the first administrator, printing its `/register?invite=`
link.

## Backups

`aspen-ul backup DIR` writes the whole deployment into a directory of its own, mode 0700 since the
dump holds the deployment's secrets, while it runs (`backup.rs`): `database.dump`
(`pg_dump --format=custom --no-owner --no-privileges`), `media/`, `aspen-ul.toml`, `acme/`, and
`backup.json`, written last. Files kept in S3 are not in it.

The files and the database are taken at one moment. The command opens a repeatable-read transaction
and exports its snapshot, then takes `media/removals.lock` exclusively, which every removal of a
file in directory storage (`delete`, `move_object`) holds shared while it removes
(`media_store::directory::REMOVALS_LOCK`), hard-links every object and record into
`backups/.staging-<pid>/`, and lets go. Only then does `pg_dump --snapshot` dump that snapshot, and
the staged files move into the backup, copied if it is on another filesystem. So no file the
snapshot names can be removed before it is linked, and removals wait only as long as linking takes.
A file written after the snapshot may be among them, one no row names. Files are only ever written
to a scratch name and renamed, so a link never sees a file change.

`aspen-ul restore DIR` refuses while the deployment runs. It moves the data directory's
`aspen-ul.toml`, `postgres/`, `media/`, and `acme/` into `replaced-<time>/`, copies the backup's in,
makes a new cluster, and restores the dump into it in one transaction. Sessions, the federation key,
and every secret are in the database, so they come back with it.

Before a start applies migrations to a database that already has some, UL dumps it to
`backups/before-migrating-<time>.dump`, keeping the newest three, so a failed upgrade can be undone
with the binary before it.

## Leaving

`aspen-ul export DIR` (`export.rs`), with the deployment stopped so nothing changes after it, is a
backup with `export.json` beside it: what the full deployment needs that the database does not say,
`public_url` exactly and the voice server UL registered for itself (`aspen-ul`, which the full
deployment removes). The federation key, every secret, and every session are in the database. The
full deployment restores the dump into an empty database and runs `aspen-migrate up`, and
`aspen-chat-server storage import DIR` uploads the files (`media_store::import_directory`): every
object but staged uploads, each with the type and disposition its record says, checked by its size
once in the bucket, and one already there at its size left as it is, so an import that stopped is
finished by running it again. `deploy/aws/migrate.py --from-ul` does the same through the API image.
`aspen-ul move-to-s3` uploads the same way into the bucket `[server.media.s3]` names, then moves
`media/` aside; UL refuses to start with that setting while `media/` still holds files.

`scripts/check_ul_export.py` checks it end to end: it runs UL with accounts, a community, messages
with a file and a picture, a reaction, a thread, a poll, a DM, and an icon, exports it, restores it
into a full deployment on services of its own, and compares every table row for row (under one time
zone and output style, since rows are compared as text), every file's size and type in the bucket, a
session from before, and the channel and its files as read back; then it moves UL's own files to a
bucket and reads them from there.

## Doctor

`aspen-ul doctor` (`doctor.rs`) says what stands between the machine and a working deployment, each
problem with what to do about it, and exits non-zero when there is any: the machine's memory, free
disk, and whether the data is on an SD card; whether the deployment runs and answers at its port
(asked of this machine under the deployment's name), and the certificate it holds; the machine's
public addresses (Cloudflare's `cdn-cgi/trace` at 1.1.1.1 and its IPv6 twin), whether it is behind a
router, the ports a router must forward, and an `announced_address` that does not name them; each
name's `A` and `AAAA` records; and, once every name points here, HTTPS at each name with a
certificate browsers accept and plain HTTP's redirect and refusal. Whether the internet reaches the
media ports, which only a call shows, it leaves to the operator.

## Operator commands

`aspen-ul <command>` runs any of `aspen-chat-server`'s operator commands against the deployment, in
its own process, with its answer on standard output and its logs on standard error. A command
changes the database directly, as it does in the full deployment, and publishes what it changes on
the bus, which here is the running server's memory: so the command reaches it through the control
socket the server serves, `run/control.sock`, readable by UL's user alone (`aspen_bus::remote`).
Over the socket a command publishes, sizes and purges streams, and reads and writes buckets; what
only a server does (subscribing, reading streams through consumers) is refused there. Every place a
command reaches the bus asks `AspenConfig::connect_bus`, which answers the process's own bus
(`use_process_bus`) when it has one.

With the deployment stopped, a command starts PostgreSQL itself and stops it after, and what it
publishes reaches no one, since no one is connected to hear it. A server starting refuses a data
directory another one serves, which it tells by its socket answering, and replaces a socket a
stopped one left.

## Access and what clients hold

Ultra Lite adds no route and no record: what each reads and is told is decided by the same code as
in the full deployment, which `scripts/check_permissions.py` checks against Ultra Lite itself with
`--ul`, and against the full deployment keeping its files in a directory with `--media directory`.
The files' origin is never `public_url`'s, so a file a browser opens cannot act as the web client.

## Checks

The checks of the full deployment run against Ultra Lite too, with `--ul` (`scripts/stack.py`'s
`UlStack`): `check_permissions.py`, `check_mana.py`, `check_calls.py` (calls between browsers
through the voice server within it), and `smoke_servers.py`. They run a debug build with
`--runtime`, a directory linking the PostgreSQL `package_ul.py --postgres-only` built and the
check's web client, and read the database with the bundled `psql` over the data directory's socket.
What only the full deployment has is said and left out: the permissions check's scenario of Valkey
losing presence keys, since the short-lived store here is the process's memory, which loses nothing
while it runs, and `estimate-capacity`, a command of `voice_server`'s own. The smoke check instead
removes the voice server's registration while it runs, which lists it in the fleet as unregistered
as it would a voice server elsewhere, and starts Ultra Lite again, which registers it anew.

`check_ul.py` checks a package as an operator runs it, following the operator guide on a Debian 12
machine under systemd in a container: `install`, `init` with a certificate in files, the redirect
and refusal of plain HTTP, a restart and a crash, a backup while it runs and its restore, an upgrade
to a package carrying another runtime (the same binary, its web client holding one file more), and
`export`. `check_ul_export.py` takes an export into a full deployment and compares the two. CI runs
all of them, the package checks on runners of each architecture
(`docs/development/distribution.md`).
