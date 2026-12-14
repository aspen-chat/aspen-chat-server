# Publishing

## `publish_event`

`publish_event(state, conn, scope, event)` takes an `EventScope` naming the ids the caller has: a
channel, a message, a session, a community, a membership, or a user.

- It resolves the rest on the caller's connection. So an event published inside a transaction can
  name rows that transaction wrote.
- Events are published before their transaction commits; see [Settling and resyncs](settling.md).

## `expected_kind`

`expected_kind` pairs every event variant with the kind of scope it must be published with.

- It is a match with no wildcard arm. An entity added without deciding its routing does not compile.
- A scope of the wrong kind is refused at run time.

## Events about a user

An event about a user (their profile) is published once to every community they belong to, once to
themselves, and once to their profile subject `aspen.events.p.{user}`, which the connections of
their DM partners follow (see
[Subjects and the feed](subjects-and-feed.md#profiles-of-dm-partners)).

- Every copy carries the same `Aspen-Event-Id` header, surfaced as `eventId` on the frame.
- The client drops repeats.
- The copies are bounded by `[limits] max_communities_per_user` (500 by default), enforced where
  memberships are made, plus the two of the user's own.
- The profile copy is noted under the user as their own subject's copy is (`events::noting`), so a
  rollback after publishing is answered with `userResync` on their own subject.

## `publish_events`

`publish_events` publishes several events in order, the same way.

1. It hands every copy to NATS on the server's one connection.
2. Only then does it wait for the acknowledgements.

The stream keeps them in the order given, while the caller waits one round trip for them all.

## Operator commands

Operator commands that change what someone may do (`admin`, `communities set-owner`) publish through
`app::events::Publisher`. It is the same publishing, without a server context.

## Adding an event

1. Add its variant to `MessageEnumSource` (`server/wire/src/message_enum.rs`): an entity, whose
   `Create`, `Update`, and `Delete` events are generated, or one event of its own, marked
   `custom_event` ([`message_gen`](../../development/message-gen.md#entity-level-annotations)).
2. Give it an arm in `expected_kind`, the kind of scope it is published with, and in
   `app::events::rechecks_of`, whether it changes who may be in a call or what they may do there.
   Neither match has a wildcard, so the server does not build until both are decided. Nor do the
   readers that decode it (`ModelChange::of`, the event feed's `Glanced::own`, the plugin observers'
   `Seen::of`, `voice_client`'s ring watch), each of which names it among what it acts on or what it
   passes over.
3. Publish it with `publish_event` inside the transaction that makes the change, to a scope that
   reaches everyone who holds the record (What a client already holds stays in step, in
   `AGENTS.md`).
4. When it can change who may view a channel or category, `ModelChange::of` (`app::visibility`)
   reads it and `visibility::KINDS` names its kind, so the event feed decodes it and its community
   model follows it ([The community model](visibility.md#the-community-model)). A kind the feed
   reads of a user's own events (`event_feed::OWN_KINDS`), and one a plugin observes
   (`observe::OBSERVED_KINDS`), is named the same way.
5. In the client, `RecordStore.applyEvent` (`client/packages/protocol/src/store.ts`) gains a case
   for it, with the children a deletion takes, after the client's code is regenerated
   (`client/AGENTS.md`, The server contract is generated).
6. When it grants or shows something, `scripts/check_permissions.py` gains a scenario for it
   ([Checks](../../development/checks.md#access-and-held-state)).
