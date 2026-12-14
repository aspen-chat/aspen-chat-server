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

The `error` frames before 4429 and 1013 carry `retryAfterSeconds` (`null` on the others), which the
client waits at least, spreading every retry over a growing window (see
[Catch-up and connection limits](event-routing/catch-up.md)).

## What the client sends

After `identify` the client sends only:

- `{"type":"activity"}` and `{"type":"watchPresence","userIds":[…]}` (see
  [Presence](event-routing/presence.md))
- `{"type":"attending"|"stoppedAttending"}` (see [Push](push.md))
- `{"type":"typing"|"stoppedTyping","channelId":…}` and `{"type":"viewing","channelIds":[…]}` (see
  [Typing](typing.md))

## What the server sends

The server replies `{"type":"ready","userId":…,"resumed":bool,"serverTime":…}` (`serverTime` is the
API server's clock as the frame is written, by which the client judges the times the server stamped)
and then `{"type":"event","sequence":N,"event":{…}}` frames.

- `sequence` is the JetStream stream sequence. A client that reconnects with `resumeAfter` set to
  the last sequence it processed gets exactly the events it missed and `resumed: true` when that
  position is still within `MAX_EVENT_AGE`, otherwise the usual replay window and `resumed: false`,
  which tells it to rebuild its cached state from REST. What a catch-up leaves out is reported on
  `ready` too ([Catch-up](event-routing/catch-up.md)).
- Each `event` payload is an object tagged with `serverEvent` (the entity) and `type` (`create`,
  `update`, `delete`) with the record's fields at the top level, plus a few custom events such as
  `voiceSpeaking`. The frame's `eventId` names the event when it may reach the client more than
  once, and is `null` otherwise; its `widensAccess` names a community when the event lets the reader
  view or do something there they could not before
  ([Visibility](event-routing/visibility.md#widening-access)), and is `null` otherwise; the client
  then asks again for what it was refused.
- What happens and is never kept, who is typing and changes to the presence of those a connection
  watches, comes as `{"type":"ephemeral","event":{…}}` frames instead, with no sequence, never
  replayed on resuming.

The server pings every 30 seconds and drops peers that miss two pongs.
