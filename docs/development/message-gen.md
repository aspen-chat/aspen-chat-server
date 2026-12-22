# `message_gen`

`message_gen` is a procedural macro system which generates, for each record type Aspen handles, the
wire record, the REST request bodies, and the server events, all from one definition so they cannot
drift apart. Request bodies are used with the REST API, while server events are used with the
WebSocket event API.

`message_gen` is invoked inside of `server/wire/src/message_enum.rs`, in the `aspen_wire` crate,
which holds what the server and its clients exchange: the generated types, the IDs, and the types
the records hold (`Permission`, `ChannelType`, `Card`, and the rest), each re-exported from the
`app` or `api` module that uses it. The macro is applied to an enum where each variant defines an
entity and its fields. From this single definition, the macro generates:

- **Record structs** — plain data structs (with Serialize, Deserialize, ToSchema, JsonSchema) in
  `aspen_wire::message_enum` (`api::message_enum`), returned by REST reads and carried by `Create`
  events
- **Request structs** in `aspen_wire::message_enum::request` — `{Entity}CreateRequest` (every
  client-settable field) and `{Entity}UpdateRequest` (updatable fields as `Option<T>`, merge-patch
  semantics). Identifiers and parent references are never in a body; they come from the URL path or
  the session. Neither struct is generated when it would be empty (a `React` is created by `PUT` on
  a URL that already names everything).
- **ServerEvent enum** in `aspen_wire::message_enum::server_event` — with `Create`, `Update`,
  `Delete` variants per entity, used in the WebSocket event stream. It derives `Deserialize` too, so
  every Rust reader of the stream (the event feed, plugin observers, `voice_client`, the bench)
  decodes the types the server wrote rather than a copy of them. An `Update` event's nullable field
  reads through `aspen_wire::double_option`, as a patch's does: absent is unchanged, `null` a clear.
  Each record with an `Update` event has `merge`, which writes the event's fields onto it by those
  rules, so a client holding records (the GPUI client's store) applies updates from this one list of
  fields.
- **ServerEventKind**, beside it — each variant's kind alone (strum's `EnumDiscriminants`), named as
  its `serverEvent` tag, which `publish_event` writes in the `Aspen-Event` header. A reader matches
  it by name, with no wildcard, and decodes only the kinds it acts on, so a new event does not build
  until each reader has decided it. A test in `aspen_wire` holds its names to the tags in the
  event's schema.

The Diesel impls of the ids and of the types the records hold are `aspen_wire`'s `database` feature,
which `app` turns on, so a reader outside the server builds without Diesel.

A variant's `///` docs describe its record in the schemas (a `custom_event`'s, its event). A field's
`///` docs, and any other attribute on it that is not `message_gen`'s, go on the field wherever it
appears (the record, both requests, and the `Update` event), so they must read right on each. They
are what client authors read of the field in `openapi.yaml` and `event_schema.json`, so they say
what it is to someone who never sees the server: its meaning, unit, limits, and what `null` means.
Pointers into the server's code (`app::report`, a constant's name) go in a `//` comment beneath
them, which is for the enum's readers alone. A test fails on any property of the published schemas
without a description (`every_schema_property_is_described`, in `api::schema`), and the input limits
are schema keywords written from the constants themselves (`api::schema::limits`).

A record's `Option` field is required and nullable in its schemas: the record always carries it,
`null` or a value. It is optional only where its absence means something: `default` (a deployment
that predates it leaves it out) or a `skip_serializing_if` among its `record(...)` attributes. An
update request's and an `Update` event's fields stay optional, since absent there means unchanged. A
`custom_event`'s `Option` fields are required the same way.

## Field annotations

- `#[message_gen(id)]` — Marks the primary identifier field. Required for each entity.
  Server-authoritative by default (server generates the ID).
- `#[message_gen(id = "client_authoritative")]` — The client provides the ID value (through the URL
  path, for example an emoji or an invite code).
- `#[message_gen(parent)]` — The owning record, supplied through the URL path on create
  (`POST /channels/{channel}/messages` sets `Message.channel_id`). Implicitly permanent; excluded
  from both request bodies.
- `#[message_gen(permanent)]` — Field is set at creation and cannot be updated. Included in
  `CreateRequest` but not `UpdateRequest`.
- `#[message_gen(permanent = "server_mutable")]` — As above, but the server may still change the
  field (`User.name`, which a moderator's reset renames; `Message.attachments`, which taking a file
  off changes), so the `Update` server event carries it. An update request that gives a permanent
  field ignores it, as it ignores every field it does not list.
- `#[message_gen(server_authoritative)]` — Server controls this field entirely. Clients cannot set
  or modify it (e.g., timestamps, author IDs).
- `#[message_gen(server_authoritative = "mutable")]` — As above, but the server may change the field
  after creation (e.g., `Message.edited_at`), so the `Update` server event carries it as an
  `Option<T>` alongside the client-updatable fields. Set it in the event only when it changed.
- `#[message_gen(default)]` — The field may be absent from a create request and from the record (in
  the schemas), and is then its type's default (`Role.hoist`). A non-nullable field added to an
  entity that already exists needs it, since the API changes only by addition: clients that predate
  it create without it, and newer clients read records from deployments that predate it.
- `#[message_gen(default = "create")]` — On a client-settable or permanent field, the field may be
  absent from a create request alone, and is then its type's default; records always carry it, so
  their schemas still require it (`Message.attachments`: a message posted without it has none).
- `#[message_gen(default, with = "path")]`, `#[message_gen(default = "create", with = "path")]` — As
  above, but the default is what the function at `path` returns rather than the type's
  (`IdentityProvider.enabled`, on unless a create says otherwise). The path is read where the enum
  is, in `aspen_wire`.
- `#[message_gen(secret)]` — Accepted on create but excluded from records and events. Used for
  genuinely secret inputs (passwords, invite codes) and for inputs the server transforms rather than
  stores (`Poll.duration_seconds`, which becomes `closes_at`).
- `#[message_gen(secret = "updatable")]` — As `secret`, and the update request may replace it too,
  as a field that cannot be cleared; it is still never read back (`IdentityProvider.client_secret`).
- `#[message_gen(updatable)]` — Clients change the field after creation but do not set it at
  creation: it is in the record, the update request, and the `Update` event, not the create request
  (`ReportCategory.hidden`). It takes no other kind's annotation, nor `default = "create"`.
- `#[message_gen(record(...))]` — The attributes inside go on the record's field alone, not on the
  requests or events (a `serde(skip_serializing_if = …)`, which would change what a request means).
  A field the record alone holds (`server_authoritative` without `"mutable"`) may carry such
  attributes directly; `record(...)` is for a field that is also in a request or an event. A
  `secret` field refuses it.

## Entity-level annotations

- `#[message_gen(no_commands)]` — No request structs are generated for the entity, and it needs no
  `id` field: only the server writes it, or requests of another shape do (`VoiceSession`,
  `VoiceParticipant`, `CommunityBan`). Its record and its `Create`, `Update`, and `Delete` events
  are generated as for any entity.
- `#[message_gen(no_create)]` — The update request is generated and the create request is not: the
  record is made by a request of another shape (`Invite`, whose create may name its own code;
  `Attachment`, made by an upload; `FederatedDeployment`, whose create names its domain). It refuses
  `no_commands`, and the fields only a create request carries (`secret`, `permanent`,
  `default = "create"`); a field set where the record is made is `parent` when the path names it and
  `server_authoritative` otherwise.
- `#[message_gen(custom_event)]` — The variant is no entity but one server event, copied into
  `ServerEvent` as written (its fields its own, its other attributes kept), with no record, request
  structs, or `Create`/`Update`/`Delete` wrapper: `UserPreferencesChanged`, `ChannelRead`, and the
  others the enum marks so. Its `serverEvent` tag is its name in camelCase. It takes no other
  entity-level parameter.
- `#[message_gen(no_events)]` — No `Create`, `Update`, or `Delete` event is generated, only the
  record and requests: for a record no client holds through the stream (`ReportCategory`,
  `NewsletterPost`, the dashboard's). It refuses `server_authoritative = "mutable"` and
  `permanent = "server_mutable"`, which say an update event carries what the server changes.
- `#[message_gen(create_included = "MessageIncluded")]` — The `Create` event carries, beside the
  record's own fields, an `included` object of the named type: the related records a reader needs to
  show the new record, keyed as a REST read's `included` keys them, so a client shows it without a
  read of its own, which the event can outrun (it is published before the transaction commits). The
  event's payload is `aspen_wire::Created<Record, Included>`, which derefs to the record; its schema
  is `{Record}Created`, the record's own schema and `included` beside it (`allOf`), so generated
  code keeps the record's type. `Message` names `MessageIncluded`, its files and its author. It
  refuses `no_events` and `custom_event`, which have no `Create` event.

Every request takes fields it does not know, since clients newer than the deployment send them; a
client checks a capability before sending what an older deployment may not know (The REST API in
`AGENTS.md`).

## Patches of what is not an entity

`#[merge_patch]` (`aspen_wire::merge_patch`) gives a hand-written struct the rules of an
`{Entity}UpdateRequest`, for a patch of something that is not an entity: a slice of the deployment
settings, the federation gates, an email account, a bot's settings, an installed plugin, a scheduled
message, a passkey's name. Each field is written as the value it sets:

```rust
#[merge_patch]
#[derive(Debug)]
pub struct DeploymentProfileUpdateRequest {
    pub display_name: Option<String>, // null clears it
    pub icon: Option<IconId>,
}
```

A field of type `T` becomes an `Option<T>`, absent or a value, whose schema takes no `null`; an
`Option<T>` becomes an `Option<Option<T>>` read through `aspen_wire::double_option`, in which `null`
is `Some(None)`. The struct reads camelCase and derives `Deserialize`, `ToSchema`, `Default` (a
patch that changes nothing), and `Clone`; a field's other attributes stay on it. Both it and every
generated update request implement `aspen_wire::MergePatch`.

## Types the server sends, written by hand

`#[sent]` (`aspen_wire::sent`) gives a hand-written type the server sends (a response, a frame, a
record held inside one) the records' rule for `Option` fields: each one it always writes is required
and nullable in the schemas it derives, `ToSchema` and `JsonSchema` alike, as its serde attributes
decide. A field `skip_serializing_if` or `skip` leaves out, or one `default` says a sender may leave
out, stays optional, and so does one whose `schema` or `schemars` attributes already say. It goes
above the type's `#[derive(...)]`. `scripts/check_lockstep.py sent` fails on a type that derives
`Serialize` and a schema but neither carries `#[sent]` nor is listed there with its reason, so a new
response cannot leave it out by accident. A response does not leave a field out to save bytes:
absence always means something.

## When a body is not generated

A request body written by hand is listed in `api::hand_written` with one of its reasons (`Why`): the
id is chosen by the client and sent in the body, it is another path to a record the macro owns, the
record is a single row or a computed view, or it is not a merge patch at all. A merge patch among
them takes `#[merge_patch]`, which the list's `patch::<T>` requires of it. A test over the OpenAPI
document fails on a `POST`, `PUT`, or `PATCH` body that is neither generated nor listed, on an entry
no operation takes, and on an entry the macro also generates. A record that differs from the macro's
model only by an option it lacks gets the option; one that differs in what it means stays out, since
tying it to the macro would make every change to the macro's rules a change to it.

The same document holds that no body refuses fields it does not know.
