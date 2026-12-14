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
  memberships are made (`community::MembershipCap`), plus the two of the user's own.

A bot belongs to as many communities as add it, since bots and plugins' principals are exempt from
the cap. So an event about a bot is published to its own two subjects in the request, and to its
communities by an `announceUser` job (`app::profile_fanout`) saved in the same transaction:

- The job publishes the same payload with the same headers, `Aspen-Event-Id` included, to 200
  communities a step, in order of id, each step committing on its own.
- A plugin's note on a bot (`EventScope::PluginNote`) goes the same way, to its own subject alone in
  the request and, by the job, to those of its communities where the plugin runs as each step finds
  them (`plugin::annotation::shown_in`); its profile subject gets no copy, as a person's does not.
- Each event is a job of its own, keyed by the bot and the event's id, and waits while an older one
  about the same bot stands, so every community hears a bot's events in the order they were made.
- A step's copies are noted as a request's are, so a step that rolls back after publishing is
  answered with `communityResync`.
- A community the bot joins after the walk passed it reads the bot as it stands when it learns of
  the membership.
- The profile copy is noted under the user as their own subject's copy is (`events::noting`), so a
  rollback after publishing is answered with `userResync` on their own subject.
- A bot's deletion is the exception: it is told to its communities as the `retireBot` job takes the
  bot out of each, after any `announceUser` job about it has finished (see
  [Deleting a bot](../bots/bot-accounts.md#deleting-a-bot)).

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
   readers of the stream, which match its kind (`ServerEventKind`, generated with the event) by name
   and decode only the kinds they act on: `ModelChange::read`, the event feed's `Glanced::own`, and
   the plugin observers' `Seen::read`, as well as `voice_client`'s ring watch, which matches the
   decoded event.
3. Publish it with `publish_event` inside the transaction that makes the change, to a scope that
   reaches everyone who holds the record (What a client already holds stays in step, in
   `AGENTS.md`).
4. When it can change who may view a channel or category, `ModelChange::read` (`app::visibility`)
   decodes it, so the event feed's community model follows it
   ([The community model](visibility.md#the-community-model)).
5. In the client, `RecordStore.applyEvent` (`client/packages/protocol/src/store.ts`) gains a case
   for it, with the children a deletion takes, after the client's code is regenerated
   (`client/AGENTS.md`, The server contract is generated).
6. When it grants or shows something, `scripts/check_permissions.py` gains a scenario for it
   ([Checks](../../development/checks.md#access-and-held-state)).
