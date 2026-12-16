# Sessions and their ending

A session is the API server's record of one call. It exists from the first participant's report
until the last one leaves.

## Where it lives

| Piece                                              | Code                                     |
| -------------------------------------------------- | ---------------------------------------- |
| Applying a report                                  | `app::voice::sessions::apply_report`     |
| Choosing between a recorded and a reported session | `record_session`                         |
| Reaper                                             | the `reapVoice` job (`app::voice::reap`) |

## Applying a report

`apply_report` turns each report into rows and client events inside one transaction:

| Event              | Types                        |
| ------------------ | ---------------------------- |
| `voiceSession`     | `create`, `delete`           |
| `voiceParticipant` | `create`, `update`, `delete` |
| `voiceSpeaking`    | custom event                 |

A participant's `update` carries their mute, deafen, hold, and sharing state together, from a
`participantState` report or a snapshot (`record_state`), or their `speaking` alone, from a speaking
change, which `voiceSpeaking` follows ([Voice reports](voice-reports.md#speaking-changes)).

Every field of `voiceParticipant` that clients hold changes only through these events, published to
the call's channel inside the transaction that writes it, with the value as written, so a client
open throughout holds what a read returns. A participant's record is read and announced to the
call's channel alone: who can see the channel sees who is in its call, and losing the channel stops
its events as it stops every other of the channel's.

A voice server reports a session only once it holds the room.

Community reads sideload calls with `include=voice`, as the DM list does.

## Silence and the reaper

All under `[voice]` in `aspen.toml`:

| Setting                   | Default         | Effect                                                                                                                                                                                                                                                                |
| ------------------------- | --------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `offer_silence_seconds`   | a minute        | A silent server is not offered to new joiners. A call bound to it is ended with `serverLost` by the next join offer for its channel (see [When a server dies](#when-a-server-dies)); the joiner gets fresh candidates. Join offers carry it as `offerSilenceSeconds`. |
| `session_silence_seconds` | fifteen minutes | The reaper ends every session on a server silent this long: the calls of a dead server nobody tries to join.                                                                                                                                                          |
| `idle_session_seconds`    | a day           | The reaper ends any call that has gone this long without ever holding two people at once.                                                                                                                                                                             |

Nested `[voice]` keys can be set from the environment with a double underscore, for instance
`ASPEN_VOICE__IDLE_SESSION_SECONDS=30`. Tests shorten the limits this way.

- The reaper is a recurring job (`reapVoice`, every fifteen seconds; see [Jobs](../jobs/index.md)),
  which one server runs at a time.
- Each step ends at most fifty calls of each kind, each in a transaction of its own.
- Both of its reads judge age by the database's clock (`now()`), never an API server's, so which
  server runs it changes nothing. Calls alone are read through a partial index on `alone_since`;
  calls of silent servers through a `UNION` of one branch per way of being silent (no report within
  the limit, never a report and started before it, found lost and not heard from since).
- Ending a call locks its session's row once its participants are gone.
- When two end one call at once (the reaper, a join offer, and a voice server's report), the second
  finds it ended. The call is recorded once.
- `session_silence_seconds` is minutes rather than seconds so a call survives a brief outage of the
  report link (NATS restarting, a voice server reconnecting), whose lost reports its next snapshot
  repairs, and minutes rather than hours since a dead server's calls stay on record, showing their
  people in them and taking the commands no one hears, for at most this long.

## When a server dies

A voice server that dies stops reporting, but the calls it held stay recorded until something ends
them. A server counts as silent once it has not reported for `offer_silence_seconds`, or at once
when it is found lost (below). Three things end its calls, in this order:

1. **A join offer for the channel** (`servers::join_offer`). Once the server is silent, the first
   person to ask to join the channel's call ends the recorded session with `serverLost`, in a
   transaction of its own, before being offered fresh servers. The call's people are told to rejoin,
   as any `serverLost` does. The offer notes the lost call's start, starter, and whether it had
   company in Valkey (`voice_carried:{channel}`, kept for as long as a report of the new session is
   believed), and `record_session` reads the note when the new server's `sessionStarted` arrives, so
   the call goes on with its record as if the row had still been there (see
   [When a room is lost](#when-a-room-is-lost)). The note is deleted only once that report's
   transaction commits, so a report that fails and is delivered again finds it again. A Valkey
   outage loses the note, and the call starts afresh.
2. **A new server's `sessionStarted`**, when a joiner reaches one before any offer found the server
   silent (see [When a room is lost](#when-a-room-is-lost)).
3. **The reaper**, after `session_silence_seconds`, or at its next run for a server found lost, for
   the calls nobody tried to join.

### Found lost

The call's own participants try to resume on the server until its grace
(`voice_protocol::signal::RESUME_GRACE_SECONDS`) runs out, then ask for a join offer naming the
server they could not reach (`POST /api/v1/channels/{id}/voice/join?unreachable={server}`). Both
engines do so (`VoiceCall` in `client/packages/protocol/src/voice.ts`, and `voice_client`).

- The API server takes the word only of someone whose channel's call is on that server, or who was
  offered it lately (`was_offered`), and only of a server not already silent.
- It probes the server over NATS (`voice::probe`): a request on `aspen.voice.probe.{server}`,
  waiting a second for the answer, and a second like it when the first goes unanswered. A server
  that is gone has no subscription, which NATS says at once; one that hangs takes the two seconds.
  Every check of one server that starts while a probe of it is out waits on that probe, so the
  people of one call cost each API server one probe. No database connection is held while it waits.
- A server that misses both is found lost: its `last_report_at` is copied to `lost_at_report`, and
  it counts as silent until it reports again, which is compared on the report stream's own clock.
  The offer then ends the call and names servers that answer, so the rejoin takes a second or two
  after the grace. Every API server reads the column, so none offers it again.
- A server that answers is offered again. A client that still cannot reach it waits the offer's
  `offerSilenceSeconds`, and up to a quarter of it more at random, and asks once more, naming it
  again; by then a server that went quiet for good is silent. Failing that, the call fails.
- A probe this API server could not send (its own NATS link down) changes nothing.

The engines' waits are written once, in `voice_protocol::timing::CALL_TIMING`, which the phones'
engine reads and the web client's is generated from (`voice_signal_schema.json`'s `x-callTiming`).

## When a room is lost

When a voice server reports a session and one is already recorded for that channel, `record_session`
decides which is the channel's call by where the recorded one is.

| Recorded session is on                                                        | Result                                                                                                            |
| ----------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------- |
| the reporting server itself (a room it lost, to a restart say)                | Recorded session ends with `serverLost`. Its participants rejoin, and their offers now name the reporting server. |
| a silent server (one the joiner could not reach, which offers no longer name) | Same as above.                                                                                                    |
| another server that still reports                                             | See [Duplicate rooms](#duplicate-rooms).                                                                          |

## Duplicate rooms

A join token made while the channel had no call names up to ten servers and admits one connection to
each. Two people starting the call at once, or one person using the token twice, can open rooms on
two of them.

When the recorded call is on another server that still reports:

1. The recorded call goes on. The reported room is a second call in the channel and is not recorded.
2. Its server is sent `VoiceCommand::Close`.
3. The voice server tells everyone in it the call is closing (`kicked` with reason
   `serverStopping`).
4. Their clients rejoin and are offered the recorded call's server.
5. Every later report of the room (a snapshot, a join) finds it unrecorded and is refused or ignored
   the same way. It never displaces the call it duplicates.

## Ending reasons

Every ending publishes a `voiceSessionEnded` event with a reason just before the session's `delete`.
Its participants' rows go in one statement with no `voiceParticipant` `delete` of their own: the
session's `delete` says they are gone, and every reader drops a session's participants with it (the
client's `RecordStore` in `#removeVoiceSession`). A `voiceParticipant` `delete` is published only
for someone leaving a call that goes on.

| Reason          | When                                                                                                                                                                            | Client rejoins?                                                                   |
| --------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------- |
| `empty`         | The last participant left                                                                                                                                                       | No                                                                                |
| `serverLost`    | A snapshot left the session out, the room was lost (above), or its server stopped reporting and a join offer or the reaper ended it ([When a server dies](#when-a-server-dies)) | Yes                                                                               |
| `idle`          | `idle_session_seconds` passed without two people at once                                                                                                                        | No. The client shows a dialog saying the call was ended to free server resources. |
| `serverRemoved` | Its voice server was removed                                                                                                                                                    | Yes                                                                               |

A client whose voice server closed its place with reason `serverStopping` also rejoins.

### Rejoining

The client rejoins the channel on its own after a random delay of at most one second. **Why:** the
participants of a lost call do not all hit the API server in the same instant.
