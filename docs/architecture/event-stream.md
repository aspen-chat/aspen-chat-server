# The event stream

The WebSocket event stream is served at `/api/v1/events` (`server/api/src/event_stream.rs`). It is
not part of the OpenAPI document; `event_schema.json` describes every frame in both directions (root
type `EventStreamProtocol`, with `ClientMessage` and `ServerMessage`), generated from the frame
types in `aspen_wire::event_stream`, which the GPUI client reads and writes too. Which events reach
which connection is [Event routing](event-routing/index.md).

## Identifying

Browsers cannot set headers on a WebSocket upgrade, so authentication is in-band: the client's first
frame must be `{"type":"identify","sessionToken":"…","resumeAfter":<sequence>?}` within ten seconds,
or the server closes with code 4408 (4400 for a malformed frame, 4401 for a bad token), after
sending an `error` frame with a localized `detail`. The upgrade URL takes `?locale=` for the
language of those details (see Localization in `AGENTS.md`).

## Closing

| Code | When                                                                                                                                                      |
| ---- | --------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 4401 | Its sign-in ends (after the `signInsEnded` event) or expires                                                                                              |
| 4410 | Its account is banned (after `accountBanned`)                                                                                                             |
| 4403 | The deployment starts requiring a second factor it lacks                                                                                                  |
| 4428 | The deployment requires a verified email address its account does not have                                                                                |
| 4429 | One more stream than `[limits] max_event_streams_per_user` or `max_event_streams_per_address` allow on that server, or one past its account's rate limits |
| 1013 | The server is too busy to take it on (`serverBusy`)                                                                                                       |
| 1001 | Its server is stopping (Going Away; no `error` frame before it), identified or not                                                                        |

The `error` frames before 4429 and 1013 carry `retryAfterSeconds` (`null` on the others), which the
client waits at least, spreading every retry over a growing window (see
[Catch-up and connection limits](event-routing/catch-up.md)).

### When the server stops

An API server told to stop (SIGTERM or SIGINT, to `aspen-chat-server` or `aspen-ul`) stops
listening, then closes every event stream it holds with 1001 (`GOING_AWAY_CLOSE_CODE` in
`aspen_wire::event_stream`), wherever the stream is: waiting for `identify`, being set up, or
streaming. Each stream follows `event_stream::Stopping` from its upgrade (`event_stream::upgrade`),
and is dropped at whatever it awaits when the stop comes, as its task would be. It waits up to two
seconds (`GOING_AWAY_ANSWER_WAIT`) for its client's answering close, and the server waits for every
stream to let go of its socket, for at most `[connections] shutdown_seconds`, before it returns and
the process ends. Other connections, and the requests in flight on them, end with the process.

The client treats 1001 as a dropped connection: its session stands, and it reconnects after the
spread wait a drop takes and resumes from the last event it processed, on this server once it is
back or on another, so a restart does not bring every client back at once. Why 1001, and why the
wait for each client is short: [Design notes](event-routing/design-notes.md#reconnect-storms).

## What the client sends

After `identify` the client sends only:

- `{"type":"activity"}` and `{"type":"watchPresence","userIds":[…]}` (see
  [Presence](event-routing/presence.md))
- `{"type":"attending"|"stoppedAttending"}` (see [Push](push.md))
- `{"type":"typing"|"stoppedTyping","channelId":…}` and `{"type":"viewing","channelIds":[…]}` (see
  [Typing](typing.md))

## What the server sends

The server replies `{"type":"ready","userId":…,"resumed":bool,"serverTime":…,"pluginCatalogue":…}`
(`serverTime` is the API server's clock as the frame is written, by which the client judges the
times the server stamped; `pluginCatalogue` the revision of the plugins it runs, by which the client
tells whether to read `GET /plugins` again) and then `{"type":"event","sequence":N,"event":{…}}`
frames.

- `sequence` is the JetStream stream sequence. A client that reconnects with `resumeAfter` set to
  the last sequence it processed gets exactly the events it missed and `resumed: true` when that
  position is still within `MAX_EVENT_AGE`, otherwise the usual replay window and `resumed: false`,
  which tells it to rebuild its cached state from REST. What a catch-up leaves out is reported on
  `ready` too ([Catch-up](event-routing/catch-up.md)).
- Each `event` payload is an object tagged with `serverEvent` (the entity) and `type` (`create`,
  `update`, `delete`) with the record's fields at the top level, plus a few custom events such as
  `voiceSpeaking`. A `create` may also carry `included`, the related records a reader needs to show
  the new record, keyed as a REST read's `included` is (a message's files, and its author with their
  membership; `create_included` in [`message_gen`](../development/message-gen.md)): the event is
  published before its transaction commits, so a read sent on it can find nothing yet. The frame's
  `eventId` names the event when it may reach the client more than once, and is `null` otherwise;
  its `widensAccess` names a community when the event lets the reader view or do something there
  they could not before ([Visibility](event-routing/visibility.md#widening-access)), and is `null`
  otherwise; the client then asks again for what it was refused.
- What happens and is never kept, who is typing and changes to the presence of those a connection
  watches, comes as `{"type":"ephemeral","event":{…}}` frames instead, with no sequence, never
  replayed on resuming.

The server pings every 30 seconds and drops peers that miss two pongs.
