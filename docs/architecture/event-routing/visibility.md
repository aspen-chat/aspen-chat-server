# Visibility

A shard decides whether each reader may see each of a community's events, from a model of the
community's permissions attached to the event.

## Headers

| Header           | Carried by                                                                                              | Decides                                                                                    |
| ---------------- | ------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| `Aspen-Channel`  | A channel's events, and a community channel's own events (its creation, moves, deletion, and overrides) | The channel whose View channel permission decides who gets them. For a thread, its parent. |
| `Aspen-Category` | A category's own events and its overrides'                                                              | The category whose overrides decide who gets them (below).                                 |
| `Aspen-Requires` | Events that need a community permission besides membership                                              | The permission.                                                                            |
| `Aspen-Creator`  | With `Aspen-Requires`                                                                                   | One member who receives the event anyway.                                                  |
| `Aspen-Event-Id` | Every copy of an event about a user                                                                     | See [Publishing](publishing.md#events-about-a-user).                                       |
| `Aspen-Event`    | Every event                                                                                             | Nothing: it names the event's kind, its `serverEvent` tag (below).                         |

`publish_event` sets `Aspen-Event` from the event's `ServerEventKind`, which `message_gen` generates
with `ServerEvent` and `aspen_wire`'s tests hold to the `serverEvent` tags serde writes. The feed
reads the kind (`events::kind_in`), from the header or, for an event without one as an older server
publishes, from the payload's tag read whole (`events::kind_of`), never by searching its text, which
may carry JSON of a plugin's making. It matches the kind by name and parses further only the kinds
it reads (a membership, a DM, a change to the model, an end of the stream).

A header that restricts who receives an event (`Aspen-Channel`, `Aspen-Category`, `Aspen-Requires`)
and that this server cannot read, such as a permission a newer server on the same stream names, is
not taken for no header: the event reaches deployment moderators alone on this server
(`FeedEvent::unreadable`), and the first one is logged. An `Aspen-Creator` that cannot be read names
no one.

## The community model

The dispatcher holds an `app::visibility::CommunityModel` of each community a local connection
reads.

- It holds the owner, role permissions, each channel's category, and the overrides.
- It is loaded with the first connection that needs it; a connection registering while it is held
  loads none.
- The dispatcher applies the events that change it, in stream order.
- It attaches the model as it then stands to each of the community's events.
- A shard decides each reader's view from that model and the roles the reader holds. It follows
  those roles from the reader's own `userCommunity` events, and keeps each reader's sorted
  (`HeldRoles`), so readers holding the same roles share one decision for each event.

## Events that change who may view a channel

An override set or cleared, a move, a creation, or a deletion also carries the model as it stood
before (`FeedEvent::before`). It reaches whoever may view the channel by either model:

- those losing view learn they have;
- those gaining view learn they may look it up (see [Widening access](#widening-access));
- nobody else learns the channel exists.

## Widening access

An `event` frame carries `widensAccess`, the community, when the event lets its reader view or do
something there they could not before (`event_feed::Delivered::widens`), decided for each reader as
the event is routed or caught up:

- on the reader's own subject, joining the community, or a role given to them there;
- on the community's, a change to its model that, judged on the model before it and after it
  (`CommunityModel::widens`), gives them a community permission or shows them a channel or category
  that stood before and was hidden from them. A creation widens nothing, since it brings what it
  made; nor does a deletion, nor anything for a deployment moderator.

A change to a role is judged only for those holding it (or everyone's), and each set of roles once,
as visibility is. Its frame is serialized once for every reader it widens, as the plain frame is for
the rest. The client, told so, asks again for whatever the deployment refused it and reads the
community again; it guesses at none of this itself.

## Categories

A category's events reach those whose roles its own overrides leave View channel there
(`CommunityModel::can_view_category`).

| Event                                                                                   | Also reaches                                          |
| --------------------------------------------------------------------------------------- | ----------------------------------------------------- |
| An override's change                                                                    | Those who could view it before (`FeedEvent::before`). |
| Its deletion (`ModelChange::CategoryDeleted`, which drops its overrides from the model) | Only those who could view it before.                  |

A category the model holds no overrides of is decided by the community's permissions alone (see
[Roles and permissions](../roles-and-permissions/index.md)).

## Edge cases

- A channel the model does not know (one not yet made, or deleted) nobody views. So a new channel's
  overrides, published ahead of it, reach nobody: they build the model the creation is judged by.
  `app::channel::insert_channel` publishes them a second time right after the creation, in the same
  transaction, so they reach exactly those who received it; applying an override twice leaves a
  model and a client as once does.
- A model adopted for a community whose events were retained before the dispatcher held it attaches
  to each of those the model as it stood there. So a catch-up judges them by the permissions of
  their moment, as far as the adopted model stood as it did then: one read from the database after a
  retained change to who views a channel or category already reflects it, and the catch-ups through
  the community from before the change are told `replayComplete: false` (see
  [Catch-up](catch-up.md#judging-a-catch-up-by-its-moment)).
- A permission name the model does not know (from a newer server) is passed over, rather than
  costing the whole change.

## Required permissions

The shard checks `Aspen-Requires` against the same attached model.

| Event                                                                                          | Requires       | `Aspen-Creator`         |
| ---------------------------------------------------------------------------------------------- | -------------- | ----------------------- |
| Every invite event (it carries the invite's code)                                              | Manage invites | Whoever made the invite |
| `communityPlugin` (a community's use of a plugin, whose settings may be its moderators' alone) | Manage plugins |                         |

A plugin's `pluginEvent` names a channel, a community, or neither. `expected_kind` routes it as an
event of that scope (see [Plugins](../plugins/index.md)).

## Membership list position

- A membership event's copy for the community (`events::for_community`) leaves out the member's own
  list position, `sortIndex`. Only they receive it.
- A reorder reaches only them.
- Reads likewise give `sortIndex` for the caller's own membership alone.

## REST reads

REST list reads leave out hidden channels with `app::visibility::Visibility`, the same resolver.
