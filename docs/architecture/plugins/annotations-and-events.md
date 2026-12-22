# Annotations and events

## Annotations

| Record              | Published with                                                              | Read with                                                                                                                  |
| ------------------- | --------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------- |
| `messageAnnotation` | `EventScope::Message` (the message's channel, and its `Aspen-Channel`)      | `include=annotations` on message reads, as `included.messageAnnotations`, read only for messages the read already allowed. |
| `userAnnotation`    | `EventScope::PluginNote`: the person, and the communities where it is shown | `GET /users/{user}/annotations`, which the client reads again each time a view of the person opens.                        |

- There is one of each kind per plugin and subject.
- Setting one again is an `update`.
- A person's annotations are shown only in the communities of theirs where the plugin runs
  (`annotation::shown_in`: installed, and on everywhere or turned on there). They reach the person
  and whoever shares one of those communities with them, and no one else. A bot may be in any number
  of communities, so a note on one reaches its own subject in the request and those communities
  through an `announceUser` job, a batch at a time, as any event about a bot does
  ([Events about a user](../event-routing/publishing.md#events-about-a-user)).
- `annotate-message` answers `notFound` when the plugin does not run in the message's channel, and
  in a route when the caller may not view that channel (`host::Call::notes_message`).
  `clear-message-annotation` checks the same, but also takes a note off a message deleted since it
  was set: no read shows it there, and its plugin may still keep its own notes straight.
- `GET /users/{user}/annotations` answers only the notes of plugins still granted `users.annotate`,
  which the catalogue says of each (`annotatesUsers`). A grant taken away leaves the plugin's notes
  of people unread rather than deleted, and announces nothing but the catalogue's change, from which
  clients drop the notes they hold.
- `annotate-user` answers `notFound` when the plugin runs in none of the person's communities, or
  when it does not reach them (`host::Call::reaches`). In a route the caller must share one of those
  communities with the person, unless they are the person. `clear-user-annotation` checks the same
  (`host::Call::notes_user`).

## `pluginEvent`

`pluginEvent` carries the plugin's kind and JSON payload.

- The payload is 16 KiB at most, measured both as given and as written out again for publishing.
- It goes to a channel's viewers, a community, or one user. One user is, in a route, only its
  caller, and otherwise someone the plugin reaches (`host::Call::reaches`).
- `expected_kind` routes it by which of `channel` and `community` it names.

## `communityPlugin`

A `communityPlugin` event announces a community turning a plugin on or off, or configuring it. It
carries `Aspen-Requires: managePlugins`, so only the community's managers receive its settings. Its
`update` carries `enabled` only when the plugin was turned on or off, as every update carries only
what changed.
