# The REST API

Everything lives under `/api/v1` (`api::API_PREFIX`). The API is resource-oriented so that browsers,
HTTP caches, proxies, OpenAPI tooling, and other deployments all see the shape they expect. The
rules below are summarised in `AGENTS.md`, under The REST API; this page holds them in full, with
their examples. The event stream, which is not part of the OpenAPI document, is
[The event stream](event-stream.md).

## Identity lives in the URL, never in the body

`GET /channels/{channel}`, `PATCH /messages/{message}`, `DELETE /communities/{community}`.
Collections are plural nouns; sub-resources hang off their parent
(`GET /communities/{community}/channels`, `POST /channels/{channel}/messages`). The literal segment
`@me` addresses the calling user (`GET /users/@me`, `PUT /communities/{community}/members/@me`,
`PUT /messages/{message}/reactions/{emoji}/@me`).

## Reads are `GET` with query parameters

Browsers cannot send a body with `GET`, so no read endpoint may take one. Windowed reads use keyset
parameters (`?before=`, `?after=`, `?around=`, `?limit=`) over UUIDv7 ids. A read whose parameters
cannot reasonably fit in a query string should be a `POST .../search` today and may move to the HTTP
`QUERY` method (RFC 10008) once utoipa, axum, and openapi-typescript all support OpenAPI 3.2.

## Reads that wait for a change

A client that would otherwise ask again every few seconds for something only another device moves on
(a sign-in code's progress, `app::device_link`) may ask the read to wait: `?wait=` in seconds, with
the state it last heard (`?status=`). The read answers at once when the state already differs, as
soon as it changes, or with the state as it stands when the wait is over. So:

- The wait is clamped to a named constant (`aspen_wire::device_link::MOST_WAIT_SECONDS`, 25), well
  under the sixty seconds a reverse proxy commonly allows, and to what
  `[connections] request_seconds` leaves.
- The read names what the caller heard, never "from now on", so a change made between two reads is
  answered at once rather than missed.
- Whatever changes it tells so on a core NATS subject once the change is written; every server's
  waiting reads hear it. Nothing keeps those words, so one lost costs a read the rest of its wait.
- A read refused, or one the caller may not see, answers at once as it would without waiting.
- An older deployment ignores `wait`, so a client keeps its interval as the least time between two
  reads it begins, and asks no faster of a deployment that answers at once.

## Reads may sideload related records with `?include=`

A read that supports it accepts a comma-separated list of relationship names
(`GET /users/@me/communities?include=channels,categories,members`) and always returns the
`{data, included}` envelope from `api::include` (`Sideloaded<T>` for one record, `SideloadedList<T>`
for a list), whether or not `include` was given, so the generated client sees one response type per
endpoint. `included` is keyed by record type (`communities`, `channels`, `categories`, `users`,
`userCommunities`, `messages`, `attachments`, `reactions`, `polls`, `pollVotes`, `ownWriteIns`,
`readStates`, `channelMutes`, `categoryCollapses`, `voiceSessions`, `voiceParticipants`,
`customEmoji`, `notificationTexts`); a key is present exactly when the caller asked for the
relationship that produces it, and holds the same wire records the entity's own endpoints return.
The member sample is capped, but the caller's own membership of each community is always among
`userCommunities`, because it carries the order of their community list. Each endpoint declares its
accepted names as an enum (`api::community::CommunityInclude`, `api::message::MessageInclude`,
`api::invite::InviteInclude`, `api::dm::DmInclude`) and parses the parameter with `IncludeSet<E>`,
documented in OpenAPI as an array with `style = Form, explode = false`; a name the enum lacks is
ignored, never refused, since a newer client or another deployment's may ask for a relationship this
version does not have. Sideloads are batched in the `app` layer, one query per relationship however
many parent records there are; never load them per record. A read of one record that does not
support `include` returns the bare record.

A write whose client would otherwise read straight after it (joining a community, making one) may
take `include` too, and answers the record it wrote with `included` beside its fields
(`api::include::SideloadedWrite<T>`, `{...record, included}`), the shape a `create` event carries
its sideloads in (`aspen_wire::Created`): so the write's answer stays its record, read as before by
a client that asks for nothing, and `included` is present whether or not `include` was given,
holding a key exactly when it was asked for. Its names are those a read of the record takes, and a
write that makes a record of another kind than the one read names that one too (joining takes
`community` beside `api::community::CommunityInclude`'s names, as `api::community::JoinInclude`).
The GPUI client's code generator reads such an answer as `aspen_wire::Created`.

## Every list is an object, never a bare array

Every list is an object, never a bare array, whether or not it has anything to say beside its rows
today, so that a field can be added to a list's answer later without breaking its readers. A list
that sideloads nothing answers `api::include::Listed<T>` (`{data}`), named for utoipa through an
alias (`pub type RoleList = Listed<Role>`). A list read a page at a time by a cursor answers
`Page<T>` (`{data, nextCursor}`), or `SideloadedPage<T>` when it sideloads: it takes `?cursor=`, the
`nextCursor` of the page before; `nextCursor` is always present and is `null` on the last page,
which the server decides by reading one row more than the limit; and a cursor that does not decode
is refused with `validation`. Cursors are made by `app::cursor` from every column the read is
ordered by, so no row is looked up again. Every list a client reads past its first page is read this
way, never by a row's id as `before` or `after`, with two exceptions: reads of messages placed by
message ids (`before`, `after`, `around`: a channel's window, search, a report's context), and the
dashboard's directories, which page by `offset`. Those reads say where they end too, never leaving
it to a page's length: a channel's window and a report's context answer `moreBefore` and
`moreAfter`, whether messages older and newer than the page exist, each decided by reading one row
more than the limit on the side read (the side a `before` or `after` anchor is on is not read, and
is answered `true`), and search answers `more`. The one bare array the server answers is
`/.well-known/assetlinks.json`, whose shape Android fixes.

## List parameters use `sort=` and `filter[field]=`

A filter that is a list of names is parsed with `api::include::FilterSet<E>` and refuses a name it
does not know with `validation`, since ignoring it would answer more than was asked; `include`,
which only adds, stays lenient. When a list endpoint gains ordering or filtering, name the
parameters `sort` (a field name, `-` prefixed for descending) and `filter[<field>]`, deserialized
with `#[serde(rename = "filter[name]")]` on the query struct, so every list reads the same way. The
keyset window parameters (`before`, `after`, `around`, `limit`) stay as they are.

## Orders people chose

A community's channels and categories are listed by `sortIndex`, which people choose and which two
may share. Every read of them breaks a tie the same way: by name, compared by code point
(`COLLATE "C"`, `app::channel::ByCodePoint`), then by id (`app::channel::listed_order`,
`app::category::listed_order`). The `sortIndex` fields' descriptions say so, so a client that orders
what it holds orders them as the reads do; the GPUI client's store does (`RecordStore::channels`,
`RecordStore::categories`).

## Writes

`POST` on a collection creates and returns `201 Created` with a `Location` header (use
`api::extract::Created`). `PATCH` partially updates and returns the updated record. `DELETE` returns
`204 No Content` (`api::extract::NoContent`). `PUT` is used for idempotent set-membership operations
(join a community, add a reaction) and returns `201` when it created something, `200` when it
already existed.

## Updates use JSON Merge Patch semantics

A field that is absent is unchanged; a field that is present is written, and `null` clears a
nullable field. `message_gen` generates `*UpdateRequest` types with `Option<T>` fields, routing
nullable fields through `aspen_wire::double_option` so a JSON `null` arrives as `Some(None)`, and
keeping `null` out of the schema of a field that cannot be cleared. A patch of something that is not
a `message_gen` entity (a settings row, a view) takes `#[merge_patch]`, which applies the same rules
to its fields; nothing else names `double_option` (`scripts/check_lockstep.py merge-patches`). The
matching `Update` server events skip fields that did not change (`skip_serializing_if`), so clients
can apply them as merge patches too.

A patch that changes nothing, empty or naming only fields the server ignores (as a newer client's
may, or a permanent or server-set field, which no update request lists), answers the record as it
stands. Diesel cannot write an update that sets no column, so each update that builds its changeset
from optional fields reads the record instead when the changeset is empty (the changesets'
`is_empty`, which names every field). `scripts/check_permissions.py`'s `patches_that_change_nothing`
sends both to each `PATCH` it can reach, and a permanent field to some, which must come back
unchanged.

## Errors are RFC 9457 Problem Details

Errors are RFC 9457 Problem Details (`application/problem+json`), produced by `api::error::ApiError`
and documented as `Problem` on every non-2xx response. `code` (`api::error::ProblemCode`) is the
stable discriminator clients branch on; `title` and `detail` are localized prose. `From<app::Error>`
handles the common mappings (not found → 404, validation → 400, `Unauthorized` → 403, unique
violation → 409, anything else → 500 with a `tracing::error!`). Map to a more specific code in the
handler only when the handler knows the context (`usernameTaken`, `inviteCodeTaken`). Add a
`ProblemCode` variant rather than inventing ad-hoc error bodies.

## Extractors

Use `api::extract::{Json, Path, Query}` rather than axum's own so that malformed input yields a
Problem instead of plain text, and text holding U+0000 (an escaped `\u0000` in a body, `%00` in a
path or query), which PostgreSQL cannot store, is refused with `validation`. They keep axum's type
names on purpose; utoipa recognises handler arguments by name.

## Authentication

Authentication is `Authorization: Bearer <session token>` (`api::auth::SessionUser`), declared in
OpenAPI as the `bearerAuth` scheme. Every endpoint requires it except `GET /health` and
`GET /health/ready` (see [Health](health.md)), registration (`POST /users`), `POST /auth/login` and
`/auth/login/second-factor`, `POST /auth/token-refresh`, `GET /auth/methods`, `GET /deployment` (the
deployment's display name and icon, which the sign-in screen shows; see
[Administration](administration/index.md)) and `GET /deployment/documents/{document}` (its Privacy
Policy and Terms of Use, which it links to), the documents under `/meta` (see
[What a deployment says of itself](meta.md)), the passkey ceremony endpoints (starting a `signIn`
ceremony, reading, completing, and claiming one), the device link endpoints a device that is not
signed in uses (starting a `request`, scanning an `offer` or typing its code at
`POST /auth/device-link-entries`, claiming, and cancelling; see
[Sign-in and security](sign-in-and-security/index.md)), `GET /registration-invites/{code}` (see
[Administration](administration/index.md)), `POST /auth/federated-sign-in` and
`GET /federation/icons/{icon}` (see [Federation](federation/index.md)), the three steps of a
password reset under `/auth/password-resets` (see [Email](email/index.md)), earning a device
credential (`POST /auth/device-challenges` and `/auth/device-credentials`; see
[Sign-in and security](sign-in-and-security/index.md)), starting, claiming, and making the account
of a `signIn` flow through an identity provider (`/auth/identity-provider-flows`; see
[Identity providers](sign-in-and-security/identity-providers.md)), and the event stream. A request
to any of these without a session presents a device credential as `Aspen-Device` unless
`[rate_limits] device_exempt` lists the endpoint, and is otherwise refused with `401`
`deviceCredentialRequired`; `api::rate_limit::document_rate_limits` declares the header and that
answer on each, so handlers do not. Mark authenticated handlers with `security(("bearerAuth" = []))`
so generated clients know to send the header, and optionally authenticated ones with
`security((), ("bearerAuth" = []))`. A session whose account still owes the server a second factor
(see [Sign-in and security](sign-in-and-security/index.md)) is refused by `SessionUser` with
`twoFactorEnrollmentRequired`, and one whose email address the deployment requires verified with
`emailVerificationRequired` (see [Email](email/index.md)); the few handlers such a session may reach
take `EnrollingSessionUser` instead.

## Documentation

Every handler carries a `#[utoipa::path]` with a `tag` (the `api::TAG_*` constants), explicit
`params` for path and query inputs, and one `responses` entry per status code it can return, each
error status with `body = Problem`. The generated client's typed error handling is only as good as
these declarations.

Every property of every schema, in the OpenAPI document and the JSON Schemas, has a description
written for the people who call the API (`///`); pointers into the server's code go in `//` comments
beside it, and `api::schema`'s `every_schema_property_is_described` fails on a property without one
or a description that names server code. A request's limits are schema keywords (`maxLength`,
`maxItems`, and their minimums), set by `api::schema::limits` from the registry of limits the server
enforces and `GET /deployment` serves (`aspen_wire::limits::LIMITS`).

## Absence means something

A response never leaves a field out to save bytes. A field the server always writes, `null` or a
value, is required and nullable in the schemas, so a client's types read `T | null`; a field may be
absent only where absence says something: a sideload not asked for, a Problem's member RFC 9457
makes optional, an update event's unchanged field, or a field a deployment that predates it leaves
out (`#[message_gen(default)]`). `message_gen` marks its records' fields so, and a hand-written type
the server sends takes `#[aspen_wire::sent]`, which decides the same from its serde attributes;
`scripts/check_lockstep.py sent` fails on one without it.

## Rate limits

Rate limits apply to every endpoint (`app::rate_limit`, `api::rate_limit`). Each endpoint's limits
count along dimensions: `global`, `ip`, `network` (as `ip`, by the address's IPv4 /24 or IPv6 /48,
so hopping within one network does not multiply `ip`), `device`, `user`, `username` (sign-in only,
per account the username finds and client network), `username_failures` (sign-in only, an account's
wrong passwords from anywhere, looked at before the password is checked and counted only after a
wrong one), `ip_failures` (an address's requests whose handler says they proved wrong: a wrong
password or code, an unknown invite or refresh token), `network_failures` (as `ip_failures`, by
network), `user_failures` and `global_failures` (a signed-in user's, and everyone's, requests that
proved wrong, counted as `ip_failures` are), and `per_<param>`, `user_per_<param>`, `ip_per_<param>`
for any path parameter. A request with a valid session counts as its user and never as its address
or device, except on an endpoint nobody signs in to, where it counts as its address and only skips
the device credential; one without counts as its address and its device credential, which it must
present (`Aspen-Device`) on every endpoint someone may call without signing in but those
`device_exempt` lists, and earns by solving a puzzle (see
[Sign-in and security](sign-in-and-security/index.md)). Many people behind one address are so each
counted on their own, and the address keeps only a ceiling over them. It gets the `default` limits
wherever they apply, plus its groups' limits, with its own entry replacing its groups' dimension by
dimension; `false` removes a dimension there, the default's included. The built-in limits are
`server/app/src/rate_limits.toml`; `[rate_limits]` in `aspen.toml` is laid over them in code, a
limit given there replacing the built-in one whole. Besides the OpenAPI operations, `GET /events`
(the event stream), `GET /auth/passkey` (the passkey page, outside `/api/v1`),
`GET /.well-known/aspen` (the federation document, also outside it),
`GET /.well-known/assetlinks.json` (the Android apps that may use its passkeys, also outside it),
`GET` and `POST /email/unsubscribe` (the page unsubscribe links open, also outside it),
`GET /auth/oidc/callback` and `POST /auth/oidc/back-channel-logout` (where identity providers send
the browser back and post their logouts, also outside it), and `GET /invite/{code}` (the web
client's invite page, also outside it) can be named; the web client's other pages read nothing and
are not limited. A `HEAD` request is keyed, limited, and measured as the `GET` it runs (axum answers
it with the `GET` handler and no body). A request with a method its path lacks counts toward the
`default` limits that need no session or parameter, and a method that is not a standard one is named
`OTHER` in route keys and metrics, so made-up methods make no new buckets or series. The rules are
compiled against the real routes at startup, so an unknown endpoint, a parameter the path lacks, or
a user limit on an anonymous endpoint stops the server with a config error. Buckets are GCRA
timestamps in Valkey, shared by every API server, and a Valkey outage lets requests through with a
logged error, except on the endpoints `fail_closed` lists (those that guess a password, a code, or
an invite) and for the username limits, which it refuses with `503` `serverBusy`. Global, parameter,
address, device, and user limits are checked by a route layer before the handler
(`api::rate_limit::limit_requests`), which looks up a presented session token once and leaves it for
the session extractors; the username limits in the sign-in handler; failures by the handlers that
can tell one (`api::rate_limit::Failures`); the invite page checks its own in its handler, and over
them serves the deployment's page without reading the invite rather than refusing it. A refusal is
`429` `rateLimited` with `Retry-After`, and `api::rate_limit::document_rate_limits` adds that
response to every operation in the OpenAPI document, so handlers do not declare it. The client
address is the TCP peer, or, when the peer is listed in `trusted_proxies`, the right-most
`X-Forwarded-For` entry that is not itself a trusted proxy (read with or without a port; an entry
that is not an address ends the reading, and the client is the trusted proxy that passed it on);
IPv6 clients count by their `/ipv6_prefix` (64) network. When adding an endpoint that writes, fans
out, fetches from elsewhere, or can be used to guess something, give it its own limits in
`rate_limits.toml`.

## Caching

Every answer under `/api/v1` carries `nosniff` and `Cache-Control: no-store`
(`api_response_headers`); a handler whose answer may be kept (a federation icon) sets its own
`Cache-Control`, which the layer leaves alone.

## Wire naming

Wire naming is camelCase everywhere (`#[serde(rename_all = "camelCase")]` on every request,
response, and record type).

## Other versions and forks call this API too

Other versions and forks call this API too (clients of other deployments, since federation), so the
API changes only by addition within `/api/v1`, and a request ignores what it does not know: no
request refuses a field, a query parameter, or a key (`deny_unknown_fields` is for configuration
files alone, which `scripts/check_lockstep.py unknown-fields` holds, and a test over the OpenAPI
document refuses `additionalProperties: false` on any request body). Every client may be newer than
the deployment it calls, the Administration Dashboard among them, since the apps carry it whole: a
client checks a capability the deployment publishes (`supports` in `client/packages/protocol`)
before sending anything an older deployment may not know, rather than learning it from a refusal.
`spec/federation.md` holds the rules.
