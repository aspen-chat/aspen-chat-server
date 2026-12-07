Aspen is a free and open source federated community chat solution implemented to the highest code
quality standards. Aspen takes a lot of inspiration from the Discord chat platform, but aims to
reach an even higher degree of quality and user delight. Aspen clients will be made for iOS,
Android, Windows, Mac, and Linux.

Aspen seeks to support community text chat, voice calls, and video feeds from cameras, screen
sharing, and videogame capture via libobs.

Aspen rigidly adheres to DRY, and is split into three layers in implementation. This repo contains
the server-side implementation in `server/` and the cross-platform client in `client/` (see
`client/AGENTS.md`). Once complete, Aspen will have rigorous test suites, hardware benchmarking
programs, and infrastructure as code to aid with deploying its many docker containers.

Aspen aims to be horizontally scalable, providing a user experience suitable for millions of users,
and also to be just as suitable for communities containing less than a dozen users.

Federation, letting a user of one deployment use others, is built in five phases, all in place: each
deployment's identity, key, policy, and directory of other deployments; signing in abroad; a client
holding sessions on several deployments; DMs across deployments; and revocation, deletion notices,
and moderating foreign users. See `docs/architecture/federation/index.md`. Extend it only with
explicit direction.

## Where things are

| Path                                                                | What it holds                                                                                                                              |
| ------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------ |
| `server/`                                                           | The API server: `api`, `app`, `schema`, and the crates beneath `app` (see Layers); `server/ul/` is Ultra Lite, a deployment in one program |
| `migrate/`                                                          | `aspen-migrate` and every migration                                                                                                        |
| `message_gen/`                                                      | The macro that generates wire records, requests, and events (see `message_gen`)                                                            |
| `voice_server/`, `voice_media/`, `voice_protocol/`                  | The voice server, its media threads, and what it and the API server agree on                                                               |
| `voice_client/`                                                     | The mobile call engine the iOS and Android apps run                                                                                        |
| `bus/`, `limits/`, `metrics/`, `sockets/`, `tls/`, `config_values/` | Crates both servers share                                                                                                                  |
| `client/`                                                           | Every client app, one pnpm workspace; see `client/AGENTS.md`                                                                               |
| `plugins/`                                                          | The example plugins, each a workspace of its own                                                                                           |
| `bench/`, `bench_protocol/`                                         | `aspen-bench`, the load test ([`bench/README.md`](bench/README.md))                                                                        |
| `spec/`                                                             | What other programs must agree with: the federation and push protocols, the plugin interface, and the vector files both sides' tests run   |
| `scripts/`                                                          | Development tools and the end-to-end checks                                                                                                |
| `deploy/`                                                           | The container images, the AWS configuration, and the templates it writes settings from                                                     |
| `docs/architecture/`                                                | How each server feature works, and why (see Architecture reference)                                                                        |
| `docs/operators/`                                                   | The guide for people who run a deployment                                                                                                  |
| `docs/development/`                                                 | The guides for working on Aspen, below                                                                                                     |
| `docs/diagrams/`                                                    | The whole drawn in Mermaid                                                                                                                 |

The servers are Rust: Axum on Tokio, Diesel (async) on PostgreSQL 18 or later, NATS JetStream for
events, and Valkey for short-lived shared state. [Tech stack](docs/development/tech-stack.md) names
every library and what it is used for.

### Guides for working on Aspen

- [Building and running](docs/development/building-and-running.md): the services, migrations, the
  web client and the server, regenerating the schemas, two deployments that federate, tokio-console,
  and sccache.
- [Configuration for developers](docs/development/configuration.md): how the servers read their
  settings, a development deployment's values, the code behind each setting, and the deployment
  settings.
- [Command line](docs/development/cli.md): the API server's flags and operator subcommands.
- [Checks](docs/development/checks.md): the end-to-end checks (smoke, permissions, NATS memory,
  mana, calls in browsers and on phones, push, Ultra Lite) and the stack they run.
- [CI](docs/development/ci.md): what each workflow runs, and how a workflow pins the actions and
  versions it uses; read it before editing one.
- [Builds for other machines](docs/development/builds-for-other-machines.md): baseline builds, Ultra
  Lite packages, the container images, and the AWS configuration.
- [Distribution](docs/development/distribution.md): how each build reaches people and updates.
- [HTTPS in development](docs/development/local-https.md) and
  [WebRTC builds](docs/development/webrtc-build.md).
- [Adding an entity](docs/development/adding-an-entity.md), and
  [`message_gen`](docs/development/message-gen.md)'s annotations.

## Building and running

```
docker-compose up -d                          # PostgreSQL, NATS, Valkey, storage, a mail catcher
cargo run -p aspen-migrate -- up
(cd client && pnpm install && pnpm build)
cargo run -- --no-https --port 8000           # public_url is the Vite dev server's, http://localhost:5173
```

After a schema-changing migration, regenerate `server/schema/src/schema.rs`
(`cd server/schema && diesel print-schema > src/schema.rs`). Whenever API types change, regenerate
the schemas (`cargo run -- --gen-openapi-schema`) and the client's code (`pnpm codegen` in
`client/`). [Building and running](docs/development/building-and-running.md) has the rest.

## Architecture

Aspen uses PostgreSQL for data persistence, and in order to meet the highly real-time expectations
of a chat app Aspen uses NATS JetStream in order to deliver a stream of events. These events
describe changes to the chat environment that the user should be aware of, such as new messages,
user online status, and more. NATS JetStream operates in memory, and preserves events for up to 1
minute. This allows time travel along the event stream up to 1 minute backwards in time. Aspen uses
this to alleviate the symptoms of race conditions that may arise inside the PostgreSQL database when
populating the client's initial state. Clients do not connect to NATS JetStream directly, and
instead access this information through a WebSocket API provided by the main API server.

Aspen provides a REST API, along with an autogenerated `openapi.yaml` document which enables client
software to automatically generate code which meets the API expectations. Additionally, the JSON
types provided in the WebSocket event stream are described in `event_schema.json` which is a JSON
Schema document.

### Layers

The server is split into three layers, each a crate of its own:

- **`server/api/`** (`aspen_api`) — HTTP handlers and request/response types. Strictly concerned
  with HTTP interactions. Should not contain business logic, database queries, or message broker
  interactions. Think of this as a frontend to the app layer. Types the app layer needs (such as
  `app::channel::MessageWindow`) belong in `app`, not here; `api` depends on `app`, never the
  reverse. The `message_gen`-generated records and request types both layers share are in the
  `aspen_wire` crate (`server/wire/`), which `api::message_enum` names. The crate names `aspen_app`
  as `app`, so its paths read as the layers do.
- **`server/app/`** (`aspen_app`) — Business logic. Responsible for checking permissions and
  carrying out the operations expected of each API endpoint. Contains the `MaybeLoaded` lazy-loading
  pattern, event publishing, shared context (`GlobalServerContext`), the configuration
  (`aspen_config`), and the ID types, which it re-exports from `aspen_wire`.
- **`server/schema/`** (`aspen_schema`) — Auto-generated Diesel schema code. Files here should not
  be edited by hand; alter them by adding a migration in `migrate/src/migrations/`, applying it with
  `cargo run -p aspen-migrate -- up`, and then running `diesel print-schema > src/schema.rs` from
  `server/schema/`.

`server/src/` is the `aspen-chat-server` package: its process (`main.rs`: the allocator, command
line, logging, and runtime) and a library the process runs and other processes can share, the
listener (`serve`, with its connection limits in `connections`) and the operator subcommands
(`run_command`, `operator`). `server/ul/` is `aspen-ul`, a deployment in one program, which runs
that library, the API, and the voice server inside one process (see Ultra Lite). Beneath `app` are
crates that need nothing of it, each re-exported from the `app` module that uses it, so a path
through `app` names it wherever it lives:

- `aspen_wire` (`server/wire/`): what the server and its clients exchange, the IDs, and the SQL
  trait macros (`wire_name_traits!` and the rest).
- `aspen_locale` (`server/locale/`): the catalogue, `t!`, and each request's language
  (`app::locale`).
- `aspen_previews` (`server/previews/`): decoding, resizing, and encoding attachments' previews,
  running the SVG renderer, and videos' posters. It names `aspen_svg_render` (`server/svg_render/`)
  without its `render` feature, for the protocol alone; with it, that crate is the program
  `aspen-svg-render`, which needs nothing of the workspace.
- `aspen_search_text` (`server/search_text/`, `app::search::search_text`): what a message is
  searched by, its content with a space between every two words written without one, which
  `aspen-migrate` uses too.
- `aspen_plugin_runtime` (`server/plugin_runtime/`): the bindings `spec/plugin.wit` generates, the
  engine and its epoch, and a call's limits.
- `aspen_database` (`server/database/`, `app::database`): connecting to PostgreSQL as `database_url`
  says, with libpq's TLS parameters over OpenSSL (`postgres-openssl`), for the pool, the operator
  commands, `aspen-migrate`, and tests. Connect through it, never `AsyncPgConnection::establish`,
  which cannot use TLS. Its `Pool` times every wait for a connection and every statement run on one
  (`latency`), which the dashboard charts (see Administration); take pooled connections from it,
  never from a deadpool pool of your own.
- `aspen_sockets` (`sockets/`, shared with the voice server): listening sockets of one address
  family each, so a server listens over IPv4 and IPv6 on one port, and which default addresses a
  machine without a family leaves out.
- `aspen_tls` (`tls/`, shared with the voice server): each service's TLS files, NATS connections
  made with them, and the warning for NATS reached without TLS.
- `aspen_bus` (`bus/`): the message bus behind Aspen's own types (subjects, streams and their
  consumers, key-value buckets), which `GlobalServerContext::bus` and `app::events::Publishing` hand
  out, shared with the voice server, `aspen_limits`, and `aspen-bench`; NATS JetStream is
  `aspen_bus::Bus::Nats`, and of their code only what connects names `async_nats`; `Bus::Memory`
  holds the same in the process, for a deployment of one API server.
- `aspen_ephemeral` (`server/ephemeral/`): the short-lived state every API server shares behind
  Aspen's own types (keys that expire, counters, sets, pipelines, and each Lua script as a method of
  its own: rate limit buckets, channel mana, attention, attempt counts, badges), which
  `GlobalServerContext::ephemeral` hands out; Valkey is `aspen_ephemeral::Ephemeral::Valkey`, and of
  `app` only `context`, which builds the client, names `fred`; `Ephemeral::Memory` holds the same in
  the process, bounded in bytes, for a deployment of one API server.
- `aspen_outbound` (`server/outbound/`, `app::outbound`) and `aspen_link_preview`
  (`server/link_preview/`): requests to other hosts, and fetching and reading pages for link
  previews.
- `aspen_webpush` (`server/webpush/`, `app::push::webpush`), `aspen_federation_core`
  (`server/federation_core/`, `app::federation::jws` and `policy`), and `aspen_email_templates`
  (`server/email_templates/`).

Code moves into one of these only when it needs nothing of `app`; what reads the database, publishes
events, or checks permissions stays in `app`. A trait impl naming one of their types goes in that
crate, or in `app` when the impl also names an `app` type (the orphan rule allows nothing else):
conversions from `app`'s types into the wire records are `From` impls in `app`.

### Request Flow

Client REST request → API handler (validate, parse) → App function (permissions, business logic,
database) → Publish event to NATS → WebSocket stream delivers event to connected clients.

### The REST API

Everything lives under `/api/v1` (`api::API_PREFIX`), shaped as browsers, HTTP caches, proxies,
OpenAPI tooling, and other deployments expect. These are the rules;
[The REST API](docs/architecture/rest-api.md) holds them in full, with examples, the endpoints that
need no session, and how rate limits count.

- **Identity lives in the URL, never in the body.** Collections are plural nouns, sub-resources hang
  off their parent, and the literal segment `@me` addresses the calling user.
- **Reads are `GET` with query parameters**, never a body. Windowed reads use keyset parameters
  (`?before=`, `?after=`, `?around=`, `?limit=`) over UUIDv7 ids. A read whose parameters cannot fit
  in a query string is a `POST .../search`.
- **Reads may sideload with `?include=`**, and then always answer the `{data, included}` envelope
  (`api::include`), whether or not `include` was given. `included` is keyed by record type, holds
  the same wire records the entity's own endpoints return, and has a key exactly when the caller
  asked for the relationship. Each endpoint declares its names as an enum parsed with
  `IncludeSet<E>`; a name it lacks is ignored, never refused. Sideloads are batched in `app`, one
  query per relationship, never per record. A read of one record without `include` returns the bare
  record.
- **Every list is an object, never a bare array**: `Listed<T>` (`{data}`), or `Page<T>` /
  `SideloadedPage<T>` (`{data, nextCursor}`) for a list read past its first page. Cursors are made
  by `app::cursor` from every column the read is ordered by; `nextCursor` is always present, `null`
  on the last page, decided by reading one row more than the limit; a cursor that does not decode is
  refused with `validation`. The exceptions are reads of messages placed by message ids, which say
  their ends as `moreBefore` and `moreAfter` (search as `more`), and the dashboard's directories,
  which page by `offset`.
- **List parameters are `sort=`** (a field, `-` for descending) **and `filter[field]=`**. A filter
  that is a list of names is parsed with `FilterSet<E>` and refuses a name it does not know;
  `include`, which only adds, stays lenient.
- **Writes:** `POST` on a collection answers `201` with a `Location` (`api::extract::Created`),
  `PATCH` the updated record, `DELETE` `204` (`api::extract::NoContent`), and `PUT`, for idempotent
  set membership, `201` when it created something and `200` when it already existed.
- **Updates are JSON Merge Patches**: an absent field is unchanged, `null` clears a nullable one
  (`aspen_wire::double_option`, re-exported by `api::extract`). `Update` server events skip fields
  that did not change. Hand-written update types follow the same pattern.
- **Errors are RFC 9457 Problems** (`api::error::ApiError`, documented as `Problem`). `code`
  (`ProblemCode`) is what clients branch on; `title` and `detail` are localized prose.
  `From<app::Error>` maps the common cases; a handler maps to a more specific code only when it
  knows the context. Add a `ProblemCode` variant rather than inventing an error body.
- **Extractors** are `api::extract::{Json, Path, Query}`, never axum's own, so malformed input and
  text holding U+0000 become Problems. They keep axum's names because utoipa recognises arguments by
  name.
- **Authentication** is `Authorization: Bearer <session token>` (`api::auth::SessionUser`, the
  `bearerAuth` scheme), on every endpoint but those listed in the full page. A request without a
  session presents a device credential (`Aspen-Device`) unless `[rate_limits] device_exempt` lists
  the endpoint. Mark authenticated handlers `security(("bearerAuth" = []))` and optionally
  authenticated ones `security((), ("bearerAuth" = []))`. Only the few handlers a session that still
  owes a second factor or a verified address may reach take `EnrollingSessionUser`.
- **Documentation:** every handler has a `#[utoipa::path]` with a `tag` (`api::TAG_*`), explicit
  `params`, and one `responses` entry per status it can return, each error with `body = Problem`.
  The generated clients' error handling is only as good as these.
- **Rate limits** cover every endpoint (`app::rate_limit`, `api::rate_limit`, built-ins in
  `server/app/src/rate_limits.toml`), and `429` is documented on every operation for you. An
  endpoint that writes, fans out, fetches from elsewhere, or can be used to guess something gets
  limits of its own there; a handler that can tell a wrong guess counts it
  (`api::rate_limit::Failures`).
- **Caching:** every answer under `/api/v1` carries `nosniff` and `Cache-Control: no-store`; a
  handler whose answer may be kept sets its own `Cache-Control`.
- **Wire naming** is camelCase (`#[serde(rename_all = "camelCase")]`) on every request, response,
  and record.
- **Other versions, forks, and deployments call this API**, so within `/api/v1` it changes only by
  addition, and a request another deployment's client may send is never refused for a field this
  server does not know: `deny_unknown_fields` is only for requests just this deployment's own
  clients send (the dashboard, bot management, security settings). `spec/federation.md` holds the
  rules.

### The event stream

The WebSocket event stream is `/api/v1/events` (`server/api/src/event_stream.rs`), described frame
by frame in `event_schema.json`, not the OpenAPI document. The client identifies in its first frame,
then receives `ready` and `event` frames numbered by the JetStream sequence, and resumes from the
last it processed; a resume that cannot be served tells it to rebuild from REST.
[The event stream](docs/architecture/event-stream.md) has the frames and close codes, and
[Event routing](docs/architecture/event-routing/index.md) who receives what.

### Event Ordering Guarantee

Updates must be sent to NATS JetStream in the same order they were committed to PostgreSQL. The
ordering can be arbitrary, but it must be consistent between the two. To achieve this, `UPDATE` SQL
queries should occur inside a SQL transaction. The correct sequence is:

1. Begin a SQL transaction.
2. Execute the update query.
3. Before committing the transaction, publish the event to NATS JetStream.
4. Wait for JetStream to acknowledge the event.
5. Only then commit the SQL transaction.

This ensures that if JetStream rejects or fails to acknowledge the event, the database change is
rolled back, and the two sources of truth never diverge in ordering.

Publishing before committing has a consequence every reader of the database lives with: a REST read
whose snapshot falls between an event's publish and its commit answers with the state from before
the event, which the client may already hold. So a REST response is never newer than an event the
client applied while the request was in flight, and the client keeps what the stream touched since
the request began (see What a client already holds stays in step). No sequence number, header, or
timestamp on a response can tell which events it reflects; only the stream can, so the stream wins.

### PostgreSQL version

Aspen runs on PostgreSQL 18 or later. 18 is the first version with `uuidv7()`, which the migrations
call (`m20260928_052552_community_roles`, `m20260928_065931_deployment_roles`), and every migration
runs on every new deployment, so the minimum can never fall below it. Development and CI run the
minimum itself (`postgres:18-alpine` in `docker-compose.yaml`), so a migration or query needing a
newer version fails there rather than on an operator's database.

The image of `docker-compose.yaml`'s `database` service is the minimum. Every other place it is
written or run (the operator guide, CI, the checks, Ultra Lite's bundled PostgreSQL, which is never
older, and `deploy/aws`) is held to it by `scripts/check_lockstep.py postgres-minimum`, which names
each one that disagrees.

Raise it when code needs something a later version added: a function, a piece of syntax, an option
of a statement, or planner behaviour a query relies on to stay bounded. PostgreSQL's documentation
and release notes name the version that added each; look it up for anything the migrations and
queries do not already use, rather than trusting that the development database has it. Propose
raising it, too, once the minimum's support ends (PostgreSQL supports each major version for five
years; 18's ends in November 2030). A higher minimum makes every operator upgrade their database
before they can upgrade Aspen, so put it to the user with the feature and what would work on the
current minimum instead, and raise it only on their decision. Then raise the compose image, change
what the check names in the same commit, and give the reason here and in the operator guide's row,
naming the feature that needs it.

### Migrations

`cargo run -p aspen-migrate -- new <slug>` scaffolds a migration in `migrate/src/migrations/` and
registers it; [Adding an entity](docs/development/adding-an-entity.md) walks through the rest.

- A migration that relies on a PostgreSQL extension creates it before its first use, whether or not
  another migration creates it too; `scripts/check_lockstep.py postgres-extensions` holds how (with
  `IF NOT EXISTS`, never dropped by a `down.sql`, named in the operator guide's PostgreSQL row) and
  catches `pg_trgm`. It cannot see that a scalar column in a GIN index needs `btree_gin`: a
  migration that indexes one so creates `btree_gin` itself.
- A migration or query that needs something a PostgreSQL newer than the minimum added raises the
  minimum, as PostgreSQL version says.
- After a schema-changing migration, regenerate `server/schema/src/schema.rs`
  (`cd server/schema && diesel print-schema > src/schema.rs`); never edit it by hand.

### `message_gen`

`message_gen` generates, for each record type, the wire record, the REST request bodies
(`{Entity}CreateRequest`, `{Entity}UpdateRequest`), and the `Create`, `Update`, and `Delete` server
events, all from one definition (the `MessageEnumSource` enum in `server/wire/src/message_enum.rs`)
so they cannot drift apart. Each field's annotations say who sets it and when it may change:
[`message_gen`](docs/development/message-gen.md) lists them. A non-nullable field added to an entity
that already exists needs `#[message_gen(default)]`, since the API changes only by addition.

### Configuration

What each setting does is in the operator guide's
[Configuration](docs/operators/configuration/index.md), why each is shaped as it is in the
[configuration design notes](docs/architecture/operations/configuration-design-notes.md), and where
the code reads it in [Configuration for developers](docs/development/configuration.md).

- **A setting belongs in `aspen.toml`** (`aspen_config.rs`, `voice_server/src/config.rs`) when a
  server needs it to start or it is bound to the deployment's machines and domain, and **in the
  deployment settings** (`app::deployment_settings`, in the database, followed by every server
  without a restart) when it is a policy administrators choose.
- Every setting can be given in the environment (`ASPEN_`, with `__` between a section and its
  keys), so a new list or table setting deserializes with `aspen_config_values::list` or `table`,
  which also read it as text.
- **Do not hold one database connection while waiting for another**: give it back first, as
  `app::message` does around plugins. When every connection is held that way the pool has none to
  give, and every waiter is refused with `serverBusy` after `database_pool_wait_seconds`.

### Docs and files that change with the code

Every document describes the code as it stands, like every comment, and changes in the commit that
changes what it describes.

- `docs/operators/` is the guide for people who run a deployment: installing, every setting,
  federation, backups, and troubleshooting by problem code. It says how, not why: the reasons go in
  `docs/architecture/operations/`. A change to a setting (`aspen_config.rs`,
  `voice_server/src/config.rs`) or to what an operator must open, route, or back up updates it in
  the same commit. Tests fail on an operator command or a `ProblemCode` the guide lacks
  (`every_operator_command_is_in_the_operator_guide`, `every_code_is_in_the_operator_guide`).
- `docs/architecture/` and `docs/diagrams/`: see Architecture reference.
- `docs/development/`: a change to a workflow updates [CI](docs/development/ci.md), to a flag or an
  operator subcommand [Command line](docs/development/cli.md), to an end-to-end check
  [Checks](docs/development/checks.md), and to how a build is packaged, signed, or published
  [Distribution](docs/development/distribution.md).
- `deploy/aws/` writes `aspen.toml`, `voice_server.toml`, and NATS's configuration from
  `deploy/templates/`, which hold only `${name}` placeholders. Each server's tests load its template
  filled as `deploy/aws` fills it, and `tofu test` refuses a placeholder `deploy/aws` does not fill,
  so a setting a deployment cannot start without fails until both have it.
- `deploy/aws/migrate.py` moves an Ultra Lite deployment to AWS, its database restored from its
  export's dump and its files uploaded by `storage import`, so whatever a deployment keeps outside
  PostgreSQL and its files must be added to `aspen-ul export` and that move.

### Architecture reference

How each feature works is written up in `docs/architecture/`: one file per feature, or a folder
(`index.md` and a page per subtopic) for the larger ones. The reasons behind a feature's design are
kept apart from how it works, in `design-notes.md` in its folder or `<feature>-design-notes.md`
beside its file; `docs/architecture/operations/` holds those for the operator guide. Before working
on a feature, read its file or folder, and its design notes before changing a choice they explain,
and keep it describing the code as it stands in the same commit, as every comment must. Where this
file or one of those says "see Bots" or "described under Voice", it means the file of that title.

`docs/diagrams/` draws the whole in Mermaid: the deployment's processes and services and what NATS
carries between them, the Rust crates and their dependencies, the client packages and the schemas
generated between server and client, and the flows of posting a message, joining a call, and signing
in abroad. `scripts/check_lockstep.py` fails on a crate, a client package, or a NATS subject,
stream, bucket, or consumer they do not draw, and on an arrow between crates that is no dependency;
a service added or removed is redrawn by hand in the same commit.

- [`activity-feed.md`](docs/architecture/activity-feed.md): the activity feed: every message that
  tells its reader, and its filters
- [`administration/index.md`](docs/architecture/administration/index.md): deployment roles and
  moderation, bans from the deployment, registration invites, the deployment settings and documents,
  and fleet health
- [`attachment-previews/index.md`](docs/architecture/attachment-previews/index.md): previews of
  pictures, SVGs, and videos, messages held for them, and messages sent while their files upload
- [`background-tasks.md`](docs/architecture/background-tasks.md): the poll closer, the voice report
  listener and reaper, message kinds, and poll write-ins
- [`benchmarking.md`](docs/architecture/benchmarking.md): `aspen-bench`, seeding and purging runs,
  suspending rate limits, and the metrics both servers export
- [`blocking.md`](docs/architecture/blocking.md): what a block does on the server
- [`bots/index.md`](docs/architecture/bots/index.md): bots, their tokens, links, roles, and commands
- [`channel-mana/index.md`](docs/architecture/channel-mana/index.md): the budget a busy channel
  spends, its queue by rank and tenure, Bypass channel mana, and the bar viewers see
- [`collapsed-categories.md`](docs/architecture/collapsed-categories.md): folded categories that
  follow a user between devices
- [`custom-emoji.md`](docs/architecture/custom-emoji.md): a community's own emoji in text and
  reactions
- [`email/index.md`](docs/architecture/email/index.md): addresses and verification, password reset
  by email, the outbox, the digest, the newsletter, and unsubscribing
- [`event-routing/index.md`](docs/architecture/event-routing/index.md): event subjects, the event
  feed and its shards, visibility, `publish_event` scopes, and presence
- [`event-stream.md`](docs/architecture/event-stream.md): the WebSocket event stream's frames,
  identifying, resuming, and close codes
- [`federation/index.md`](docs/architecture/federation/index.md): every phase of federation:
  identity and keys, gates and lists, the directory, signing in abroad, DMs, and standing
- [`file-transfers.md`](docs/architecture/file-transfers.md): file transfers in calls, the STUN and
  TURN relay, and their record
- [`health.md`](docs/architecture/health.md): the two health endpoints, what each is for, and why
  neither is rate limited
- [`icons.md`](docs/architecture/icons.md): uploading icons, storing them as WebP within 512 pixels,
  and forgetting them
- [`jobs/index.md`](docs/architecture/jobs/index.md): background jobs: the `job` table, steps,
  claiming, classes, failing, recurrence, and each kind
- [`joining.md`](docs/architecture/joining.md): a community's default channel and the messages
  announcing who joins
- [`message-links.md`](docs/architecture/message-links.md): links between messages, what each reader
  finds at them, and how they are sideloaded
- [`meta.md`](docs/architecture/meta.md): what a deployment says of itself under `/api/v1/meta`: its
  schemas, version, and commit
- [`muting.md`](docs/architecture/muting.md): muting channels and DMs
- [`nats-memory.md`](docs/architecture/nats-memory.md): how large the two in-memory NATS streams
  are, and how that follows the settings and NATS's limit
- [`notifications.md`](docs/architecture/notifications.md): notification levels and what the apps
  tell of
- [`pins.md`](docs/architecture/pins.md): pinning messages, the limit, and what deleting a pinned
  message does
- [`plugins/index.md`](docs/architecture/plugins/index.md): plugins: installing, the sandbox,
  intercepting and observing, host calls, storage, routes, channel types, timers, notices, and cards
- [`push.md`](docs/architecture/push.md): waking phones through Web Push
- [`reactions.md`](docs/architecture/reactions.md): reactions, their canonical emoji, summaries, and
  reactor lists
- [`read-positions.md`](docs/architecture/read-positions.md): read positions, threads' among them,
  unread, and unread tag counts
- [`replies.md`](docs/architecture/replies.md): replying to a message of the same channel, and what
  is shown of a deleted original
- [`reports/index.md`](docs/architecture/reports/index.md): reports, their categories, cases and
  review, warnings, and the evidence kept of deleted messages
- [`rest-api.md`](docs/architecture/rest-api.md): the REST API's rules in full, with examples, the
  endpoints that need no session, and how rate limits count
- [`roles-and-permissions/index.md`](docs/architecture/roles-and-permissions/index.md): community
  permissions, roles, overrides, ranking, bans, large communities, and member search
- [`saved-messages.md`](docs/architecture/saved-messages.md): saving messages for oneself, and what
  losing access does to a save
- [`scheduled-messages.md`](docs/architecture/scheduled-messages.md): messages scheduled for later,
  the job that posts them, waiting for mana, and failed ones
- [`search.md`](docs/architecture/search.md): message search: the probe, the walk through history,
  deep rounds, and its indexes
- [`sign-in-and-security/index.md`](docs/architecture/sign-in-and-security/index.md): passwords,
  second factors, reverification, passkeys, device links, identity providers, and device credentials
- [`tagging.md`](docs/architecture/tagging.md): tagging members, roles, and everyone, and what
  counts
- [`threads-and-dms/index.md`](docs/architecture/threads-and-dms/index.md): threads, following them,
  echoes, DMs and group DMs, their calls and rings, and the system account
- [`typing.md`](docs/architecture/typing.md): who is typing: its frames, the core NATS subject,
  routing, and expiry
- [`ul/index.md`](docs/architecture/ul/index.md): Ultra Lite: a whole deployment in one program, its
  bundled PostgreSQL, and its data directory
- [`user-preferences.md`](docs/architecture/user-preferences.md): account-scoped preferences stored
  as one JSON object
- [`voice/index.md`](docs/architecture/voice/index.md): voice servers, sessions, reports, the
  reaper, and the voice server's media, signalling, and limits
- [`web-client/index.md`](docs/architecture/web-client/index.md): the web client every API server
  serves, its files and caching, and its pages' Open Graph tags

## Error Handling

Aspen uses both `thiserror` and `anyhow`, each with a distinct purpose:

- **`thiserror`** (`app::Error` enum in `server/app/src/error.rs`) — for errors that calling code
  might conceivably want to catch and handle. Each variant represents a specific failure mode
  (database error, connection pool error, config error, etc.) and can be matched on.
- **`anyhow`** — for errors that are fatal and require intervention from a server administrator or
  developer. These represent situations where the server cannot reasonably recover on its own.

The project defines `app::Result<T>` as an alias for `std::result::Result<T, app::Error>`. Error
types use `#[from]` attributes for ergonomic `?` conversion.

## Testing

Testing infrastructure is still in its early stages. The long-term goal is rigorous test suites.
Current guidance:

- Unit tests go inline as `#[cfg(test)] mod tests` within the module they test.
- Integration tests will go in a top-level `tests/` directory once the test infrastructure matures.
- Tests should hit a real PostgreSQL database via `docker-compose`, not mocks, to ensure database
  behavior matches production. A test that needs one takes the address of a migrated database from
  `aspen_database::test_database_url` (`DATABASE_URL`), which skips it without one, but panics where
  `CI` is set, so CI runs every one. The tests share one database, so each writes only inside a
  transaction it never commits (`begin_test_transaction`), or to rows of ids of its own.
- The scripts that check built servers end to end, and the stack they start, are
  [Checks](docs/development/checks.md); a feature that grants or shows something adds its scenario
  to `scripts/check_permissions.py`.

## Standards and Expectations

You are an expert level architect and senior software engineer. You will think through your actions
before you take them, and build out a maintainable and robust system which will survive scrutiny
from the most talented software professionals in the world. Consider the performance and long term
implications of your solutions before you implement them. If you receive a request which is
ambiguous, you will seek clarification. If you receive a request which is ill advised, you will
recommend against it. Time is precious, and you'd rather do it right the first time. You will always
check your work by running `cargo clippy` and fixing any new problems.

After every change to a file under `client/` or to any Markdown file, run `npm run format` in
`client/` before handing work back. It runs Prettier (`client/scripts/prettier.mjs`) over everything
under `client/` that `client/.prettierignore` does not exclude, TypeScript and JavaScript (`.ts`,
`.tsx`, `.js`, `.mjs`, `.cjs`), JSON, Markdown, CSS, YAML, and HTML, and over every Markdown file
git tracks elsewhere in the repository. The repository root's `.prettierrc` sets the width to 100
and wraps Markdown prose to it; tables and code blocks are left as written. CI runs
`pnpm format:check` and fails on any file left unformatted.

### Hold a rule by construction, then by a check, and only then in prose

Aspen strongly prefers a mechanical guarantee to a stated rule. What a machine holds stays held;
what a reader must remember is forgotten the first time someone is in a hurry. So before adding a
rule to this file or to a doc, ask which of these it can be, and take the first that fits:

1. **A shape that cannot be wrong.** Two places that must agree read one definition, generated,
   imported, included, or templated, rather than each holding a copy: `message_gen`'s records and
   events, the schemas the client's code is generated from, a constant both crates import. This is
   worth a more involved build step. It is DRY, applied as broadly as it will go.
2. **A mechanical check**, where one source is impractical (server and client, code and a template,
   a script and a workflow): a test, a lint, a CI step, or a type that fails when the two differ.
3. **Prose**, last, for what neither can hold.

The counterweight is as firm: do not conflate things that actually differ. Lists that are merely
similar, answering different questions and free to diverge, stay separate; sharing one definition
between them would tie together changes that should be independent, and uniformity is not forced on
them. Ask whether a change to one must always be a change to the other. One list, one constant
(under Assumptions nothing enforces) is this rule applied to the code.

### Check that each edit did what you meant

After every edit, read the changed region back (or its diff) and confirm the file says what you
intended: the text landed where you meant it, nothing beside it was duplicated, dropped, or left
behind, and the file still reads as one coherent whole. A replacement that matched somewhere other
than you expected, an insertion one item too high, or a block moved without its comment all compile
cleanly, so the compiler, clippy, and the type checker never catch them. The commonest result is a
doc comment stranded on the wrong item: when you add, move, or delete an item, its comment goes with
it, and the item above and below still carry their own. Shell edits (`sed`, heredocs, scripts)
report nothing about what they changed, so check their result with `git diff` before moving on.

### When access is given or taken away

Most security holes in a chat server are stale state: someone loses a permission, or a session, and
something already open keeps acting on the old answer. Every feature that shows something to
someone, or lets them do something, answers these in its architecture file in the commit that adds
it, and `scripts/check_permissions.py` gains a scenario checking the answers:

1. **Who can observe it, and by which routes?** REST reads (alone and sideloaded), the event stream
   (which subject, which `Aspen-Channel` or `Aspen-Requires`), push, the voice server, search,
   message links, the client's cache.
2. **What decides it, and where is that checked?** A read of one channel's contents goes through
   `channel_access`, whose `ChannelAccess` only that function can make, so taking one as an argument
   proves the check. A read listing what lies in several channels takes a `Visibility` and keeps
   only what it allows (`read_communities_channels`, `read_community_mutes`); never filter
   visibility in the `api` layer, where it is forgotten. An event decides its readers by its scope.
3. **When the deciding permission is lost, what happens to what is already open?** Think through
   each way it can go: a role's permissions edited, a role taken or deleted, an override, a channel
   moved, a category deleted, a member removed, banned, or leaving, the owner changed, a deployment
   role, a sign-out, a password change, a ban from the deployment, an account deleted. For each, say
   what becomes of open event streams (the side losing access receives the change and nothing after
   it), calls (`app::events::rechecks_of`), phones (`app::push`), server caches, and the client's
   cache (`RecordStore`'s pruning).
4. **When it is gained, how does a client already open find out without a reload?** Events that
   change who may view a channel reach both sides (`FeedEvent::before`); the client looks up what it
   hears of and lacks (`AspenSync`).
5. **Does every path that changes it announce it?** That includes operator commands
   (`app::events::Publisher`), background tasks (inside `app::events::noting`), and database
   cascades: either the cascade's effect is announced, or every reader (the event feed's model, the
   client's store) infers it from the event that caused it.
6. **Is it published inside the transaction that makes the change?** Then a rollback is answered by
   `communityResync` for the communities it was published to and `userResync` for the users
   (`app::events::settle`).

The code holds some of these on its own: `expected_kind` and `rechecks_of` match every event with no
wildcard, so a new event cannot be published until its routing and its effect on calls are decided;
`rechecks_of` runs those rechecks after the work commits, so no call site needs to remember them;
`ChannelAccess` and `Visibility` cannot be made without the check they stand for. Prefer extending
these to adding a rule here.

### What a client already holds stays in step

The other half of stale state is not about access: two clients looking at the same record show
different things because one of them was told of a change and the other was not, or was told and
then overwrote it. Clients never poll a record they hold; what they hold stays right only through
events, so every field a client can hold has exactly one way to change, an event, and a change that
reaches one holder reaches them all within the stream's latency. Every feature that stores something
a client holds answers these in its architecture file in the commit that adds it, and a scenario in
`scripts/check_permissions.py` checks a second client, open throughout, against one that loads
afterwards:

1. **Who holds this record, and by which routes did they get it?** Members of the communities it is
   published to, the user alone, DM partners (`aspen.events.p.{user}`, which every event about a
   user is also published to), moderators through a report, anyone through a message link or a pin.
   Each route needs the record's changes too, so publish to a scope that reaches every route
   (`EventScope::UserEverywhere` reaches communities, the user, and their DM partners), not to the
   one the feature was written for. Resolve the scope's subjects before the transaction removes what
   they are resolved from: an event about a user whose memberships the same transaction ends is
   published to no community unless they were read first.
2. **Is every field a client holds changed only through an event?** Every write to a client-held
   column, including a job's, an operator command's, a plugin host call's, a setting's side effect
   (the system account's name), and a soft delete's effect on its children (a deleted message's
   pin), publishes in the same transaction, with the fields as written (trimmed, clamped, stamped),
   and with every field that changed set in the `Update` event. A field left `None` because "it
   rarely changes" is a desync waiting for the first time it does.
3. **Is the caller's own state announced to their other devices?** A vote, a save, a read position,
   a mute, a device's sign-in to another deployment, a bot made or deleted: whatever one device
   writes about its user, their other devices hold too, so it is published to `EventScope::User`
   even when the write also publishes to a channel. The device that wrote it applies the response
   and then the same event, idempotently.
4. **Are counts carried as absolute values, or applied idempotently?** The stream replays its last
   minute to every new connection on top of a REST bootstrap that already reflects it, and a resume
   replays what a connection missed. A count built by adding one per event double-counts under
   replay unless the event carries the new total (`Poll.results`, `Channel.replyCount`,
   `ReadState.mentions`) or the client can tell a repeat (a message id it already counted, a reactor
   it already named). Prefer the total.
5. **What does a REST read overwrite?** Nothing the stream touched since the read began: the
   client's `RecordStore` keeps, per record, when an event last changed it, and every read installer
   takes the time its request was sent and keeps the held record when it is newer, never
   resurrecting a message removed since. A new read path passes that time like the rest; a new
   record type gets a touch time and, if it can be deleted, a tombstone. A list read (a window, a
   reaction summary, a member sample) is installed the same way, record by record, and a window at
   the latest keeps the messages that arrived while it was read.
6. **What does the client infer from a parent's deletion?** A soft delete publishes one event; the
   server's reads hide the children (threads of a deleted channel, pins and saves of a deleted
   message, mutes of a deleted category) through their filters. The client's store prunes the same
   children on that one event (`RecordStore`'s `#remove*` functions), or the server announces each
   child; one or the other, decided and written down.
7. **What does a catch-up leave out, and does the client hear so?** A first connection's replay and
   a resume judge each retained event by the roles and models of its moment and leave some out;
   whatever they leave out that the database's reading would have shown is reported on `ready`
   (`replayComplete`, `replayedSince`), and the client reads its state again on it. A new reason to
   leave events out of a catch-up sets `complete` false or moves `replayedSince`.
8. **When the server's copy of a thing clients cache changes outside the stream** (the plugin
   catalogue, the deployment profile, a server-side cache with a TTL), what tells open clients? A
   deployment-wide change needs a frame to every connection (`pluginCatalogueChanged`), not a
   re-read on the next mount.

A finding of this kind is cheap to make and dear to find: the server is right, the fresh client is
right, and only the client that has been open since before the change is wrong, which no test that
starts a client and reads sees. `scripts/check_permissions.py` holds two streams open across each
change for that reason; a scenario for a new record compares what the open client holds with what a
fresh read returns, field by field.

### Work grows with the answer, not with what is stored

Aspen must serve a deployment of millions as well as one of a dozen, so the cost of every request,
event, and background pass is bounded by what it returns or changes, never by how much the
deployment, a community, or an account has accumulated. A query that is fast on a development
database and reads a whole table in production is a bug, even when nothing is wrong yet. When
writing or reviewing anything that touches the database:

1. **Every query has an index that bounds it.** Check the migrations for the index that serves each
   `WHERE` and `ORDER BY`, and run `EXPLAIN` against a seeded database (`bench seed`) when unsure.
   Shapes PostgreSQL cannot bound with an index:
   - `OR` across columns or tables (`channel = ANY($1) OR parent_channel = ANY($1)`), or with a
     subquery arm: write a `UNION` of branches that each use an index.
   - A function of an indexed column (`lower(name)`, `split_part(domain, …)`, `profile->>'icon'`)
     without an expression index on exactly that expression.
   - A partial index whose predicate the query does not imply: `poll = $1` cannot use an index
     `WHERE kind = 'poll'`, and neither can the foreign key's own check.
   - A filter on a column the index does not lead with, a leading-wildcard `LIKE`, and `<>`.
   - A time bound on rows keyed by UUIDv7 written against `timestamp`: bound the id instead
     (`aspen_uuid_floor`, `read_state::position_at`), which turns it into a range on the key.
2. **Every list is limited, and every limit is clamped.** A read whose length is data-driven
   (members, messages, reactions, votes, bans, DMs, reports) takes `LIMIT` and pages by keyset
   (`?before=`, `?after=`). `OFFSET` only behind a small clamp. A count shown to people is cut off
   where it stops mattering (`count(*)` over a `LIMIT` subquery, shown as "99+"). A sample is chosen
   by an index walk with `LIMIT`, not by ranking everything and keeping the top. Name each limit as
   a constant or a setting.
3. **The database does what it is good at.** Filter, sort, count, group, deduplicate, and join in
   SQL, not by loading rows into Rust. Never one query per row (N+1): batch with `= ANY`,
   `JOIN unnest(…)`, or a `LATERAL` per parent. Insert many rows in one statement. A
   read-modify-write is one `UPDATE … SET x = x + …` or
   `INSERT … ON CONFLICT … RETURNING (xmax = 0)`, or it holds the row `FOR UPDATE`; a
   `SELECT … FOR UPDATE` of a row that does not exist locks nothing.
4. **A request does a bounded amount of work.** No statement, cascade, or loop inside a request's
   transaction touches a data-driven number of rows or publishes a data-driven number of events:
   deleting a role held by a million members, a banned user's messages, or a plugin's storage is a
   job (`app::jobs`, see Jobs), saved in the request's transaction and done in bounded steps, each
   committed on its own. A cascade's reach counts too.
5. **Every foreign key's referencing column is indexed**, or deleting (or `SET NULL`ing) the
   referenced row reads the whole referencing table.
6. **Every table that gains rows over time says what removes them.** Expired sessions and tokens,
   finished or abandoned work, unconfirmed uploads, and expired bans are swept in batches by a
   recurring job (see Jobs). Rows kept on purpose (evidence, logs) say so, and how long.
7. **Memory is bounded too.** A cache or map that gains an entry per channel, user, or community has
   a size bound and evicts (`moka`); a buffer or queue has a capacity; a value read from storage or
   the network has a byte limit.
8. **Background passes claim bounded batches.** Background work is a job; where a kind claims rows
   of its own, it claims `LIMIT n … FOR UPDATE SKIP LOCKED` in the order of an index whose predicate
   excludes rows it can never take, commits each batch, and keeps claiming while batches come back
   full, so several servers share the work and none rereads what it cannot use.
9. **Hot paths do not do per-recipient work.** Fan-out to members (push, presence, typing, badges)
   reads denormalized counters or columns kept up to date where they change, or evaluates once per
   distinct role set rather than per person.

### Implement the trait rather than working around it

When code would be simpler with a trait a type does not have, give the type the trait: derive it,
implement it, or teach `message_gen` to derive it on what it generates. Do not clone field by field
because a type is not `Clone`, sort by an inner field because an id is not `Ord`, round-trip through
`serde_json` to parse a name because an enum is not `FromStr`, or keep a second table of names
beside the serde attributes. For enums whose wire names are also their names in headers, the
terminal, and errors, `aspen_wire::wire_name_traits!` (`app::wire_name_traits!`) gives `Display` and
`FromStr` through the serde names, so those stay the only list. The ID types (`id_type!`) are `Ord`,
`message_gen`'s records and server events are `Clone`, and its update requests are `Default`, a
patch that changes nothing.

Crates that provide these traits are welcome, and the workspace uses several:

- `bitflags` for sets of flags. `Permissions` and `DeploymentPermissions` are stored as `BIGINT`
  through `aspen_wire::bigint_sql_traits!`.
- `strum` for names and lists of variants that serde does not give (`IntoStaticStr`, `VariantNames`,
  `VariantArray`).
- `smart-default` for config sections whose defaults are written on their fields, with
  `#[serde(default)]` so a missing key takes them.
- `humantime` for durations typed at the terminal.

A conversion that takes one value and nothing else is `impl From`, not a `*_to_api` function.

### Assumptions nothing enforces

Code that is right only while something nobody checks stays true is a bug that has not happened yet.
Each of these was found in this codebase many times over; look for them by name when writing and
when reviewing.

1. **A thing is known by its id, never by a name or by text that can repeat.** Usernames repeat
   across deployments, role names within a community, display names between two running programs,
   and a pid is reused. What someone picked is remembered as what it is (the composer's `Picked`
   ranges, `client/packages/app/src/features/messages/picks.ts`), not found again by searching for
   its text. A timer ends the record it was set for, not whatever holds that id when it fires. Where
   no id exists (a program's audio across its restart), match on everything stable that is known and
   act only when exactly one candidate fits.
2. **Structured text is parsed whole, then matched whole.** No `starts_with`, `contains`, `split`,
   or regular expression over a URL, a media type, a pattern, an image reference, HTML, or a
   command's output where a parser for it exists (`url::Url` and `new URL`, `attachment::essence`,
   `regex-syntax`'s AST in `bot_command::pattern`, html5ever, `json.loads`). A route is matched
   against a URL's whole path and a type against the whole media type. Where two implementations
   must read the same text alike (bare URLs, bot command patterns, pseudo-locales, permissions), a
   vector file in `spec/` that both sides' tests run holds them together, and they change with it.
3. **Failures are told apart by code, type, or constraint, never by wording.** Not an error's
   message (PostgreSQL's follows `lc_messages`), not a log line, not "any 404" or "any unique
   violation": match the `ProblemCode`, the error enum's variant with no wildcard, the violated
   index by name (`api::error::violates`), or write the statement so the error is not needed
   (`ON CONFLICT … DO NOTHING RETURNING`). Nothing branches on localized text or on a name meant for
   display.

4. **One list, one constant.** As Hold a rule by construction says, what two places must agree on is
   written once and read by both (`MessageKind::notifies`, `media_store::PublicPrefix`,
   `voice_protocol::control::inbox_prefix`, a `strum` derive for names). Where they cannot share
   code (server and client, code and a Caddy template, the example plugins' copies of `bridge.js`),
   a test or CI step reads both and fails when they differ (`scripts/check_media_prefixes.py`, the
   client's test of its TLD list against `tlds.txt`). What a client would otherwise work out from
   other fields, the server says in a field of its own (`notifies`, `actorKind`,
   `notificationTexts`). A struct whose every field must be decided on is destructured with no `..`.

5. **Every variant is decided by name.** No `_ =>`, `default:`, or trailing `else` standing for "the
   rest" where a variant added later could need another answer; in TypeScript a `Record<Union, …>`
   or a `default` that is `satisfies never`, with an explicit answer for a value a newer deployment
   sends that this build's types lack. What is not recognised gets the safe answer: an unreadable
   restriction restricts, an unknown status fails the step, an unknown annotation does not compile,
   an unknown frame is answered and is not fatal. A status class is not a decision either
   (`notices::Answer::of` names which answers end a delivery).
6. **Order and comparison are stated, and the same everywhere.** A read whose order matters has an
   `ORDER BY` down to a unique column, and an order someone chose is stored
   (`message_attachment.position`). Ids compare by code unit and instants by value (`compareIds` and
   `compareInstants` in the client), never by `localeCompare`, whose answer depends on the reader's
   language. Case is folded on one side by one function (`LIKE lower($1)` against `lower(column)`),
   never Rust's folding against PostgreSQL's. A calendar bucket names its time zone. People's text
   is compared by Unicode's rules (word boundaries, normalization), never by ASCII's.
7. **A time is judged against the clock that stamped it.** The client reads a time the server
   stamped through that deployment's `ServerClock`, whose offset comes from `ready`'s `serverTime`;
   the server decides whether a row is due in the query that reads it (`send_at <= now()`), on the
   database's clock; and what a device stamps on receipt it judges with its own. Never one machine's
   `now` against another's timestamp.
8. **A failure is reported as a failure.** `map_err(|_| NotFound)`, `.ok()`, `unwrap_or_default()`,
   and "the request failed, so there is none" turn an outage into a wrong answer. Only the refusals
   that mean it become "not there" (`plugin::host::withheld` lists them); everything else
   propagates, and a path that fails closed stays closed on every way of failing.
9. **A page ends where the data ends.** What a page leaves out is left out before the `LIMIT`, so a
   short page is the last. A cursor carries its own position, every column the order is by
   (`app::cursor`), and is never a row to be looked up again, which may be gone by the next request.
   Where a list is read by a cursor, its end is told by `nextCursor`, and the ends of a window of
   messages by `moreBefore` and `moreAfter`, each decided by reading one row more than the limit,
   never by a page's length.
10. **What belongs to a transaction is inside it.** A check is made under the lock that serialises
    what it checks, on the row as read after taking it; a log entry is written with the change it
    records; state held elsewhere (Valkey) is given up only after the commit, so a retry finds it.
    An event whose transaction rolled back is not applied again by whoever reads the stream
    afterwards (the event feed's `resync_floor`). A job that must never stop is never given up, and
    asking for it again revives one that was (`jobs::revive`).
11. **Sibling paths do the same work.** When one way to an end cleans up, announces, or installs
    (`leave`, `soft_delete`, a `RecordStore` batch), every other way to that end does too, by
    calling the same function (`Rooms::stop_source`, `saved_message::forget`), never by a copy of
    part of it.
12. **Test past the threshold.** Whatever depends on age, size, count, or state is tested with
    values on the far side of each limit, not with what a fresh fixture happens to have: a key older
    than the handover window, a message that was held, a role at the cap, zero and negative
    arguments. A test whose every case is new, small, and first passes on code that is wrong for
    everything else.
13. **A check fails when what it checks is absent.** Assert the effect (a count that rose, a row
    that exists, a field present and null), never the absence of a log phrase or of an error.
    Confirm the setup did what the scenario needs before judging the outcome, and refuse an input
    the check does not know (a scenario name, a status) rather than pass on it.
14. **What correctness or security needs kept lives in PostgreSQL.** Valkey is never durable: it
    restarts, fails over, and is emptied, so it holds only what may vanish, counters that may reset
    and records whose loss means a retry. A record that keeps something from being used twice, or a
    count whose loss hands a guesser a fresh allowance, is a row (`app::used_once`,
    `app::attempt_count`), with an index on when it ends and a sweep.

## Comments document the current code, not its history

Every comment and docstring anywhere in this repository — Rust in `server/`, TypeScript in
`client/`, SQL in `migrations/`, config in `docker-compose.yaml`, and any future language we add —
must describe the code as it stands in the tree right now. Do not write comments that contrast the
current implementation with an earlier one, explain why today's code is "better than" or "replaces"
something that used to exist, or cite removed helpers / classes / functions / modules by name as
parallels or fallbacks. A reader opening the file a year from now has no way to resolve references
like "the previous threaded implementation", "the client used to scrape this itself", "the old
command-response enums", or "`_coerce_overrides` used to need"; those references become dead weight
the moment the commit that removed the original code lands, and they actively mislead anyone
grepping for the named symbol.

Concretely, while editing:

- State invariants, rationales, and trade-offs as present-tense facts about the current code.
  "`None` means no change" is good; "`None` means no change, matching the previous hand-coded merge
  semantics" is not.
- Cross-layer references must point at _live_ code. "`LinkPreviewImageCache` mirrors `IconCache`" is
  fine because both classes exist today; "`LinkPreviewImageCache` replaces the old
  `LinkPreviewCache`" is not.
- If a non-obvious choice is only defensible by comparing to an alternative, compare to the
  _alternative_ (what the code could have done instead and why it doesn't), not to a previous
  revision of this file.
- When you refactor or delete code, sweep the comments in the same commit. A comment that names a
  helper is invalidated the moment that helper is renamed or removed; do not leave it behind to be
  cleaned up later.
- This rule applies equally to this `AGENTS.md` and to `client/AGENTS.md`. If a rule here is
  justified by a historical bug, describe the bug and the invariant it implies — do not describe the
  removed fix.
- The one narrow exception is historical context that a reader genuinely needs in order to
  understand why a rule is load-bearing (for example, "we had this exact freeze once, don't
  reintroduce it"). Even then, describe the _bug_, not the removed code that caused it.

If you catch a stale "previously / used to / legacy / the old X / the client used to scrape this"
comment while you're editing nearby code, fix it. Do not wait for a dedicated cleanup pass — those
do not happen.

## Comments say what the code cannot

The people who read this code can read code. A comment earns its place by telling them something the
code beside it does not already say plainly: why it is this way, an invariant it relies on or keeps,
what would break if it changed, a unit, a limit and where it comes from, what a caller must do, a
non-obvious consequence, or a pointer to the code or document that explains the rest. A comment that
only restates what the code plainly says is removed.

Comments that add nothing look like these:

- Narrating the next line: `// Increment the counter` over `count += 1`, `// Return the result`,
  `// Commit the transaction` over `tx.commit()`, `// Loop over the members`.
- Repeating a name: `/// The user's id.` on `user_id: UserId`, `/// Creates a new Foo.` on
  `fn new() -> Foo`, `/** Props for Button. */` on `ButtonProps`, `// Imports` over the imports.
- Restating a signature: `/// Takes a channel id and returns its messages.` on
  `fn messages(channel: ChannelId) -> Vec<Message>`, a docstring listing parameters by name and type
  with nothing more about them.
- Section labels the structure already shows: `// Tests` over `mod tests`, `// Handlers` over a
  block of handlers whose names say so, `// --- state ---` over a component's `useState` calls.
- Commented-out code. Version control keeps it.

Keep a comment when trimming it would lose something: a docstring on a public item whose name and
type leave a question open (what `None` means, which unit, whether it is clamped, who may call it,
what it costs) answers that question and nothing more. Rewrite rather than delete when a comment
narrates the code but buries one useful fact; keep the fact. Doc comments the tooling requires
(`#[utoipa::path]` descriptions shown in the OpenAPI document, schemars descriptions in the JSON
schemas, `spec/plugin.wit` docs plugin authors read) are read by people who never see the code, so
they are judged by what they tell that reader, not by what the code beside them says.

When a comment is needed because the code is unclear, first try making the code clear: a better
name, a named constant, a smaller function, a type that cannot hold the wrong value. Then comment
what is still not plain.

## Localization

Aspen uses [`rust-i18n`](https://crates.io/crates/rust-i18n) for internationalization of all
client-facing strings. The catalogue is the `aspen_locale` crate's (`server/locale/`, which invokes
`i18n!`), and translation files live in `server/locales/`. Every crate that uses `t!` imports
`aspen_locale::_rust_i18n_try_translate` at its root, where the expanded macro looks for it, so the
server holds the catalogue once.

Each request is answered in its own language (`app::locale`, which is `aspen_locale`): a layer
around every route negotiates `Accept-Language` against the locales the server has (a language
matched whole, then with its subtags taken off, `en-GB` finding `en`; English when none matches),
holds the result in a task-local for as long as the request is handled, and names it in
`Content-Language` (with `Vary: Accept-Language`). The event stream takes `?locale=` on its upgrade
URL instead, since a browser cannot set that header on a WebSocket. Work outside a request
(background tasks) speaks English. The client sets both from its own language setting, so a
deployment's errors read in the language the app shows. Two pseudo-locales are made from English at
run time (`aspen_locale::PseudoLocales`, laid over the catalogue as a rust-i18n backend): `en-XA`
accents every letter, doubles every vowel, and brackets the whole, which shows untranslated text and
whether a layout takes longer strings, and `ar-XB` sets each word right to left, which exercises
right-to-left layout. The client has the same two (`client/packages/app/src/i18n/pseudo.ts`), and
both pass `spec/pseudo_locale_vectors.json`. What a notification or an email digest hides as a
spoiler is likewise what the client renders as one: both are written out by
`app::message::notification::written_out`, and `notification::spoilers` and the client's
`remarkSpoilers.ts` both pass `spec/spoiler_vectors.json`.

### Rules

- **Never hardcode English text** in API responses, validation errors, or any string returned to
  clients. Use the `t!()` macro instead: `aspen_locale::t!` (imported at each crate's root as
  `crate::t`), which is `rust_i18n`'s translation in the request's locale, never `rust_i18n::t!`
  itself, which would answer every request in one language.
- Log messages (`tracing::error!`, `tracing::warn!`, etc.) are **not** localized — they are
  developer-facing and should remain in English.
- **Every error a person reads says what went wrong and what to do about it**, in words the person
  who sees it can act on: "%{domain}'s certificate has expired. Its administrators need to renew
  it", never "could not be reached" when the cause is known. Name the thing (the domain, the limit,
  the permission) and the one who can fix it (the reader, the other side's administrators, this
  server's). Classify failures where they happen so the specific cause reaches the message
  (`app::federation::fetch::failure` does this for requests to other deployments), and give a
  refusal its reason in `detail` rather than a generic title. A Problem's `title` may stay general
  because its `detail` carries the specifics.
- Translation keys use **camelCase** (e.g., `inviteCodeLength`, `tryAgainLater`).
- The `t!()` macro returns `Cow<'static, str>`. The `app::Error::Validation` variant and all
  manually-defined API response error/reason fields accept `Cow<'static, str>` to match. Do not call
  `.to_string()` on `t!()` output.

### Adding a new client-facing string

1. Add the key and English text to `server/locales/en.yml`.
2. Use `t!("keyName")` in your Rust code, adding `use crate::t;` to the file's imports.
3. If the string contains interpolated values, use `t!("keyName", field = value)` and reference them
   in the YAML as `"... %{field} ..."`.

### File layout

- `server/locales/en.yml` — English, the default and the catalogue every translation is made from
  (along with the pseudo-locales). `es.yml` is Latin American Spanish, in beta: informal tú,
  infinitives on buttons, and the region's words (video, computadora, configuración, reportar,
  banear). Additional locale files (`fr.yml`, `de.yml`) go alongside them and are negotiated once
  `aspen_locale::DIRECTIONS` names the language's direction (a test fails until it does); the client
  needs a catalogue of its own for each (`client/packages/app/src/i18n/locales/<language>.json`,
  beside its `en.json`, which `TRANSLATIONS` finds by itself, named in `LANGUAGES` in
  `client/packages/app/src/i18n/locales.ts`, in `BETA` while it is one, and in `NATIVE_NAMES` when
  its name is not what `Intl.DisplayNames` gives its tag), and so do the native shells
  (`client/docs/architecture/localization.md`); `locales.test.ts` and
  `scripts/check_lockstep.py translations` fail until every side has the language. The client's
  strings are ICU MessageFormat, with plurals; see `client/AGENTS.md`. A string added to either
  English catalogue is added to each translation too, or left out of it: a translation's tests
  (`aspen_locale`'s and `locales.test.ts`) refuse a key English lacks or placeholders that differ
  from English's, and a key a translation lacks reads in English.

## Git Policy

You are not to commit anything to `main` or push any branch to `origin`. If your work is deemed to
be of sufficient quality, a human will send it on for you.
