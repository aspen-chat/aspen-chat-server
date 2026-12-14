# Checks

The scripts that check built servers end to end, against deployments they start themselves.
[CI](ci.md) says which of them it runs; the workspace's own tests are under Testing in `AGENTS.md`.

| Check                                              | What it proves                                                                                                     |
| -------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------ |
| [`smoke_servers.py`](#smoke-test)                  | Both servers start, sign someone in, draw a preview, and hold a call                                               |
| [`check_permissions.py`](#access-and-held-state)   | Changes to access reach everything already open                                                                    |
| [`check_nats_memory.py`](#nats-memory)             | The NATS streams are sized to their settings and NATS's memory                                                     |
| [`check_nats_cluster.py`](#a-nats-cluster)         | Events keep their order and replay while each server of a NATS cluster is replaced                                 |
| [`check_mana.py`](#channel-mana)                   | Channel mana, end to end                                                                                           |
| [`check_calls.py`](#calls-in-browsers)             | Calls between real browsers                                                                                        |
| [`check_mobile_call.py`](#the-mobile-call-engine)  | The mobile call engine on a simulator, an emulator, or a phone                                                     |
| [`dev_push.py`, `bench_push.py`](#push)            | Pushes as `spec/push.md` says, and their fan-out                                                                   |
| [`check_ul.py`, `check_ul_export.py`](#ultra-lite) | An Ultra Lite package as an operator runs it, and leaving it                                                       |
| [`check_migrations.py`](#migrations)               | Every migration's down undoes its up                                                                               |
| `dev_federation.py check`                          | Federation between two deployments ([Building and running](building-and-running.md#two-deployments-that-federate)) |

## The stack the checks run

`scripts/stack.py` is the deployment the smoke and permissions checks (and the others below that
take `--bin`) run against, serving a stand-in web client (`scripts/web_client.py`), with a WebSocket
client of the standard library. In a worktree, set `COMPOSE_PROJECT_NAME` to the main checkout's
directory name so they find its running services.

With `--ul`, the smoke check, `check_permissions.py`, `check_mana.py`, and `check_calls.py` run
against Ultra Lite instead (`stack.UlStack`): `aspen-ul` from `--bin`, run with the PostgreSQL
`scripts/package_ul.py --postgres-only` built for this machine (`--ul-postgres` names another),
keeping its files in its data directory, and needing no service. A check of what only one kind of
deployment has says so and checks nothing there (the permissions check's Valkey losing presence
keys, the smoke check's `estimate-capacity`).

A stack is the check's alone and gone when it ends, unless it is detached: then it keeps its files
in a directory it is given, runs its processes in sessions of their own with each one's pid recorded
there, and is left running, for a later program to find and stop. `dev_federation.py`'s deployments
are detached stacks.

### Before any check

- Build every binary the stack runs, as CI's `servers` job does; a bare `cargo build` builds only
  `default-members`, the API server:

  ```
  cargo build -p aspen-chat-server -p voice_server -p aspen-migrate -p aspen-ul -p aspen-svg-render
  ```

  `--bin target/debug` then names them. A full stack runs `aspen-chat-server`, `voice_server`, and
  `aspen-migrate`, and draws SVGs with `aspen-svg-render` and the fonts in `target/svg-fonts/`
  (`scripts/svg_fonts.py`), making no SVG previews without them; `--ul` runs `aspen-ul`.

- The full stack needs `docker-compose.yaml`'s `database`, `valkey`, and `seaweedfs` services up;
  `--start-services` starts them (every check on `scripts/stack.py` takes it; `check_ul_export.py`
  runs services of its own). Each check runs a NATS of its own from the image the stack names.
- `openssl` on the path: the development authority issues certificates with it (`dev_ca.py`), and
  the permissions check's stand-in identity provider signs with it.
- The permissions check's plugin scenarios build the example plugins for `wasm32-wasip2`, the target
  `rust-toolchain.toml` lists, which `rustup toolchain install` adds.

## Smoke test

Check built servers against the services in `docker-compose.yaml`:

```
scripts/smoke_servers.py --bin target/release
```

It migrates a database of its own, runs a NATS of its own, starts both servers on ports of their own
(a development stack keeps running beside it), registers and signs in a user, has an SVG's preview
drawn (with the `aspen-svg-render` of `--bin` and the fonts in `target/svg-fonts/`, or those
`ASPEN_SVG_FONTS` names), joins a call through the voice server, reads both metrics endpoints, runs
`estimate-capacity`, and checks that a voice server whose id is not registered is listed in the
fleet and stops when started, then drops the database.

## Access and held state

Check that changes to access reach everything already open:

```
scripts/check_permissions.py --bin target/debug
```

It tries each change to who may see or do what (an override, a role given, taken, or deleted, a
move, a category deleted, a removal, a ban, a sign-out, a password change, an operator command) and
watches every place someone on either side could notice: REST reads, an open event stream, a call on
the voice server, attachments. Each feature that grants or shows something adds its scenario here
(see the revocation checklist under Standards and expectations in `AGENTS.md`). `--only` runs the
scenarios it names, and `--shard K/N` every N-th from the K-th, each on a deployment of its own, so
N machines run the whole at once, as CI does. With `--ul`, `lost_voice_servers`, which kills the
voice server under a call, says it is skipped: aspen-ul's voice server is within it.

## NATS memory

Check that the NATS streams are sized to their settings and to the memory NATS has:

```
scripts/check_nats_memory.py --bin target/debug
```

It runs a deployment whose NATS has a memory limit and a monitoring port, sets sizes from the
dashboard and the terminal, asks for one NATS has no room for, and restarts NATS with another limit
and no streams.

## A NATS cluster

Check that a deployment on a JetStream cluster of three servers, as `deploy/aws` runs it, keeps its
events through a rolling update:

```
scripts/check_nats_cluster.py --bin target/debug
```

It runs the three NATS servers in containers on a Docker network of their own, gives both servers
all three addresses and `[nats] replicas = 3`, and checks that both streams and every bucket are
kept on all three. Then, with an event stream open, it replaces each server in turn with an empty
one, posting messages before, while it is down, and once it has caught up; a post refused with
`serverBusy` while a stream elects a new leader is sent again, as an app sends it. After each
replacement the open stream must have received every message so far within `CAUGHT_UP_SECONDS` (10),
whichever server held the API server's consumer. At the end it checks that the open stream received
every message once, in order, with rising sequences, and that a connection resuming from before the
last replacement is replayed exactly what the open one received since.

## Channel mana

```
scripts/check_mana.py --bin target/debug
```

It spends a channel's mana down, has messages, edits, polls, and echoes wait, and checks that they
drain higher ranks first, that a viewer is told the level, and that what waits two minutes is
dropped (see [Channel mana](../architecture/channel-mana/index.md)).

## Calls in browsers

Check calls in real browsers against the voice server:

```
scripts/check_calls.py --bin target/debug
```

It runs a deployment whose web client is a page made of the client's own call code
(`client/packages/protocol/calls/`) and drives two people through it with Playwright
(`calls/drive.ts`), Chromium with Chromium and then with Firefox: each hears the other on an audio
slot, a camera arrives only once it is watched, a shared screen and a camera arrive together, a
screen's sound is stereo without DTX, and leaving takes it all away. Then, in calls of their own,
Bob starts watching Ann mid-call, and her voice, on a slot of its own until then, moves into her
camera's stream and plays in step with her camera, as her screen's sound does with her screen. It
needs the client's dependencies installed, Playwright's Chromium and Firefox
(`pnpm --filter @aspen/app exec playwright install chromium firefox`), and a sound server
(PulseAudio, or PipeWire's), without which Firefox plays and records only silence.

## The mobile call engine

Check the mobile call engine (`voice_client/`) with its iOS layer on a Mac's simulator or on an
iPhone paired with the Mac, or its Android layer on the emulator here or on a phone attached by USB:

```
scripts/check_mobile_call.py --platform ios --bin target/debug --build
scripts/check_mobile_call.py --platform ios --bin target/debug --build --device <udid>
scripts/check_mobile_call.py --platform android --bin target/debug --build --avd aspen-test
scripts/check_mobile_call.py --platform android --bin target/debug --build --device <serial>
```

It runs a deployment here, reaches it from the simulator's or emulator's loopback (SSH tunnels to
the Mac, `adb reverse` to the emulator or the Android phone), and runs the app's tests of the engine
(`CallEngineTests` on iOS, `CallEngineTest` on Android) and of the web view's bridge to it
(`AspenCallPluginTests`, `AspenCallPluginTest`, driving the `AspenCall` plugin from the app's own
page) against it, with a browser here as the second participant.

- With `--avd` it starts the emulator headless.
- On Android, `--device` (a phone's serial from `adb devices`, never an emulator's) builds the
  engine for the phone's ABI, expects the browser to hear the phone's live microphone rather than an
  emulator's silence, and runs `CallDeviceTest` too, what only a phone can show: the earpiece and
  loudspeaker routes with the proximity wake lock, the call through the screen off and Doze, and a
  ring on the locked screen answered and declined. Whichever it drives, every `adb` and Gradle
  command is pinned to it (`ANDROID_SERIAL`), so whatever else is attached is never touched.
- On iOS, `--device` (an iPhone's UDID from `xcrun devicectl list devices` on the Mac) serves the
  deployment and the helper to the phone over TLS at this machine's address on the network it shares
  with the Mac, with a certificate from the development authority the phone must trust
  (`scripts/dev_ca.py profile`), builds and signs the app and its tests for a device, and expects
  what a phone's CallKit and microphone give.

See [the iOS app](../../client/docs/architecture/ios-app.md) (The proof) and
[Android builds](../../client/docs/architecture/android-builds.md) (The call engine).

## Push

Check that a deployment wakes phones as `spec/push.md` says, against the deployments
`dev_federation.py up` runs:

```
scripts/dev_push.py
```

It stands in for a relay and a phone at `push.localhost`, checking each push's signature and
decrypting it (Python's `cryptography`).

`scripts/bench_push.py [--members 10000]` measures the fan-out instead: it seeds a community of that
many people with the benchmark seeder, gives each a phone at the same stand-in, has the owner post
`@everyone`, reports when the first, half, and last pushes arrived, and purges the run. Run alpha
from a release build (`up --alpha-bin target/release`) for figures worth comparing.

`scripts/push_relay_stand_in.py` stands in for the relay itself, for an app on a simulator or
emulator, which registers with it and is pushed to through it: the iOS UI tests' wrapper runs
against it ([the iOS app](../../client/docs/architecture/ios-app.md)).

## Migrations

`scripts/check_migrations.py` needs an empty database, which it leaves migrated, and the
`aspen-migrate` binary built (`--migrate` names another):

```
cargo build -p aspen-migrate
docker compose exec -T database createdb -U postgres migrations_check
DATABASE_URL=postgres://postgres:aspen_test@127.0.0.1:5432/migrations_check \
  scripts/check_migrations.py \
  --pg-dump 'docker compose exec -T database pg_dump -U postgres migrations_check'
```

It applies the migrations one at a time, dumping the schema before each, then reverts them one at a
time from the last, checking that each down leaves the schema as it was before that migration's up,
and then applies them all again. A down that fails, or leaves something behind, fails it with the
difference; extensions, which a down keeps, and the order of a table's columns are not compared.
`--pg-dump` must be a `pg_dump` at least as new as the server, which the database's container has.

## Ultra Lite

- `scripts/check_ul.py --ul target/ul/<arch>/aspen-ul` checks a package
  ([Builds for other machines](builds-for-other-machines.md#ultra-lite-packages)) as an operator
  runs it, on a Debian 12 machine under systemd in a container of its own: install, init with a
  certificate, the plain HTTP redirect, restarts and a crash, backup and restore, an upgrade to
  another runtime, and export.
- `scripts/check_ul_export.py --ul BIN [--runtime DIR] --bin target/debug` checks that a deployment
  leaves Ultra Lite whole, into a full deployment on services of its own.
