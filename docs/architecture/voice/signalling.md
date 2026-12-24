# Signalling and media

Signalling runs over the voice server's `GET /ws` socket. Frames are `voice_protocol::signal`. Media
runs over WebRTC peer connections the server holds on its media threads (`voice_media`; see
[The voice server process](voice-server.md#media-threads)).

## Where it lives

| Piece                         | Code                                                                                                                                               |
| ----------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------- |
| Frames                        | `voice_protocol::signal`                                                                                                                           |
| The socket                    | `voice_server/src/signalling.rs`                                                                                                                   |
| Rooms: who may do what        | `voice_server/src/rooms.rs`                                                                                                                        |
| Connections, offers, sections | `voice_media/src/connection.rs`                                                                                                                    |
| Forwarding, slots, levels     | `voice_media/src/thread.rs`, `levels.rs`, `keyframe.rs`                                                                                            |
| Per-section format parameters | `voice_media/src/sdp.rs`                                                                                                                           |
| A media thread stopping       | `voice_server::Failure::MediaThread`, which ends the process (`voice_server/src/main.rs`)                                                          |
| A socket's place              | `Seat`                                                                                                                                             |
| Client                        | `VoiceCall` in `client/packages/protocol/src/voice.ts`                                                                                             |
| Test server                   | `voice_protocol/examples/fake_voice_server.rs`, which sends any report or command by hand. The API server's side is tested this way without media. |

Screen sharing and game capture in the client are in
[Screen sharing and game capture](../../../client/docs/architecture/screen-sharing-and-game-capture/index.md).

## Joining

1. The client sends `identify` with the join token.
2. The server answers `ready`: the session, who is in the call and what each sends, the most audio
   slots its offers carry (`audioSlots`), the most videos it may watch (`maxWatchedVideo`), a secret
   to resume with, and the call's file offers and transfers.
3. The media thread offers the client's call connection (`offer`) with one audio slot, a connection
   needing a section to connect at all. The offer follows `ready`, being asked for under the room's
   lock. When others are in the call, `slots` then says whom each slot carries, those still to be
   offered among them.
4. The client asks to send its microphone (`send {source: "microphone"}`) as soon as `ready` comes,
   and answers the offer (`answer`, with the offer's revision).
5. Once the first offer is answered, the next adds a slot for each other microphone in the call, up
   to `audioSlots`, and a section for the microphone. The client answers with its track on that
   section.
6. Once the microphone's first packet arrives, the server says `sending` to the client and `sources`
   to everyone.

The client has its call connection's peer connection by the time it reads the first offer, though
the two clients make it at different points:

- The call engine (`voice_client`, which the phones and the GPUI client run) makes it on `ready`
  (`admitted` in `voice_client/src/call.rs`). One task reads the socket's frames and handles each
  whole before the next, `ready`'s making of the peer connection and asking for the microphone
  included, so the offer behind `ready` is read only once there is a connection to answer it on.
- The web client's `VoiceCall` makes it before `identify`
  ([Media](../../../client/docs/architecture/voice/media.md#the-calls-connection)). It handles each
  frame as it arrives, so an offer could otherwise come while the connection was still being made;
  and a browser that cannot make one fails the join before any server is tried.

## Offers and answers

The server is the only side that offers. Whatever the client wants changed is a request frame
(`send`, `stopSending`, `watch`, `restartIce`); the media thread makes the change and offers it.

- Every `offer` names its connection (`call` or `capture`), a revision, the SDP, and what every
  section carries (`sections`): a source the client sends, an audio slot, another participant's
  video, or a share's sound. A section is named with the offer that adds it, never after; only
  whether its video can play (`unplayable`, see Forwarding) is restated in a `sections` frame.
- A connection never has two offers outstanding. Changes made while one waits are gathered into the
  next, offered as soon as the answer is applied. So neither side handles a collision.
- An answer is to the revision it names. An answer to a revision the connection no longer waits on
  (given twice, or late) is let be, and the outstanding offer still stands.
- An offer unanswered for `ANSWER_TIMEOUT` (ten seconds), or an answer that cannot be applied, fails
  the connection.
- Each section names the stream it belongs to (its `a=msid`). A person's camera is in
  `{user}-camera`, with their audio slot while the client watches it, a screen and its sound in
  `{user}-share`, and any other audio slot in `slot-N`. A browser plays the audio and video of one
  stream in sync.
- A section no longer wanted goes inactive and stays, idle, until the next want of the same kind and
  direction takes it over, so a connection holds no more sections than it has needed at once, and an
  offer does not grow as people watch and stop watching.
- A section taken over into another stream is sent on new SSRCs. A section taken over in its own
  stream keeps its SSRCs, and its sequence numbers run on from where it went idle.
- Nothing is sent on a section before the answer to the offer that gave it its content and stream,
  so a client knows whose media a section carries before any arrives.
- When ICE on a connection goes disconnected (a client that moved network), the server offers an ICE
  restart. A client asks for one with `restartIce`, again while it stays lost. Either way the next
  offer carries new ICE credentials, and the connection is found by the new username fragment from
  then on: a browser checks a new generation from ports of its own, which no route knows yet.

### A connection failing

| Failure                                                                       | `Failure`        |
| ----------------------------------------------------------------------------- | ---------------- |
| An offer unanswered for ten seconds                                           | `AnswerTimedOut` |
| An answer that cannot be applied                                              | `BadAnswer`      |
| ICE or DTLS ended it                                                          | `Disconnected`   |
| ICE and DTLS not done within `CONNECT_TIMEOUT` (thirty seconds) of its making | `NeverConnected` |
| str0m panicked inside one of this connection's calls (caught)                 | `Internal`       |

- A call connection that fails takes its participant out of the call with `kicked`
  `connectionFailed`, and the client rejoins.
- A capture connection that fails stops the sources the helper sends, tells the others (`sources`),
  and refuses each of them to the client as a refused `send` naming it (see [Sending](#sending)),
  whether it still waited to be sent or was live, so the client stops those and nothing it sends on
  the call connection.

## Connections

| Connection | Held by                                                                                      | Carries                                                                                                        |
| ---------- | -------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------- |
| `call`     | Every participant, from joining to leaving                                                   | Everything they send from the browser, and everything they receive                                             |
| `capture`  | The desktop shell's game capture helper, and a phone's call engine, while they send for them | The sources asked for with `external: true`: a game's picture and its sound, or a phone's screen and its sound |

- One call connection per participant carries both ways: one ICE and DTLS, one set of candidates,
  one thing to restart on a network change.
- The capture connection is made with the first `external` source and goes with the last. It is
  negotiated through the client like any other: the client hands each `capture` offer to the helper
  and returns its answer.
- Every connection is ICE lite on the server's side, with host candidates of every media address:
  UDP, and passive TCP for clients UDP cannot reach.

## Sending

| Source        | Kind  | Sent from                                                                                                  |
| ------------- | ----- | ---------------------------------------------------------------------------------------------------------- |
| `microphone`  | audio | the call connection                                                                                        |
| `camera`      | video | the call connection                                                                                        |
| `screen`      | video | the call connection, or the capture connection (a game, `external`)                                        |
| `screenAudio` | audio | the call connection (sound the browser captured with a screen), or the capture connection (a game's audio) |

1. `send {source, external?}` asks for a section. The server checks the grant, refuses a source
   already sent (one of each per participant), and offers a receiving section for it on the call
   connection, or on the capture connection when `external`.
2. The client answers with its track on that section.
3. The source's first packet makes it live: the server checks the grant again, says `sending` to the
   client, and tells everyone what the participant now sends (`sources`). The others are told of a
   source only once its media arrives.

- `stopSending` ends one: its section goes from the next offer, and the others are told when it was
  live.
- Switching a device changes the track on the same section, with no signalling.
- A refused `send` is a non-fatal `error` naming `send` as `refused` and the source it asked for as
  `source`, and the client stops that source alone. A voice server that predates `source` leaves it
  out, and a client then stops every source still waiting to be sent (not yet `sending`), since it
  cannot tell which was refused; `spec/send_refusal_vectors.json` holds both clients to this. A
  `send` the server cannot read (a source it does not know) is refused with `source` `null`.
- The grants each source needs are in
  [Rechecks and grants](rechecks.md#what-the-voice-server-enforces-on-each-source).

## Receiving

What a client receives is bounded whatever the size of the call, so an offer's size is too.

### Audio slots

- A call connection starts with one audio slot and gains one for each further other microphone in
  the call, up to `AUDIO_SLOTS` (sixteen, `voice_server/src/rooms.rs`). It never has fewer than it
  had: a call renegotiates only while it grows towards the limit.
- While everyone else's microphone fits, each has a slot, and slots move only as people come and go.
- Past that, at the end of each 300 ms level interval, the slots go to those speaking now, then the
  most recently loud, then who joined first. A muted microphone, which sends nothing, ranks last and
  gives up its slot at once. An occupant stays in its slot while it is among those chosen, so a slot
  changes speaker only to make room.
- Nobody the client silenced (`silence`) is given one of its slots.
- `slots` tells the client whom each slot now carries, those that changed, before anything of a new
  occupant is sent on it. The client plays a slot at the volume it gives that person.
- A slot whose occupant's camera the client watches is in that camera's `{user}-camera` stream, so
  their voice plays in sync with it. Every other slot is in a stream of its own, `slot-N`, and
  changes occupant with `slots` alone: no offer, the same SSRC, sequence numbers running on.
- Watching a camera moves its owner's slot into the camera's stream in the offer that adds the
  camera. Stopping leaves the slot there until its occupant changes, when the slot goes back to
  `slot-N` by offer.
- A slot that moves stream does so on new SSRCs, and nothing of its occupant is sent on it until
  that offer is answered; what they said meanwhile is held, up to a second (`HELD_AUDIO_PACKETS`),
  and follows the answer at once.
- Each packet carries the speaker's SSRC as its CSRC for clients that read contributing sources.

### Video by watching

- `watch {video}` names the video the client shows, replacing what it watched before, at most
  `MAX_WATCHED_VIDEO` (25, given in `ready` as `maxWatchedVideo`); those past it are left out.
- The server offers a section for each watched source that is being sent, and takes away those no
  longer named. A source watched before it is sent gets its section once it is.
- A watched screen whose sender also sends `screenAudio` brings a `shareAudio` section beside it,
  except to the sharer themself: a client watches its own game share for a preview, and is not sent
  its sound back.
- A video section starts on a keyframe. Until one arrives the server asks the source for one by PLI,
  at most once per source every 300 ms however many receivers wait. A receiver's own keyframe
  request goes on to the source the same way.
- `setReceiving {mid, receiving}` stops or resumes one received section with no renegotiation: video
  off screen, someone muted for this client alone. A resumed video section waits for a keyframe
  again.

### Silencing

- `silence {voices, shares}` names the people this client plays at nothing: their voice, and their
  share's sound. Each list replaces the one before, and is cut at the call's
  `max_participants_per_call`.
- Those in `voices` take none of the client's audio slots, so someone set to nothing never holds a
  slot that another speaker could use. Those in `shares` are offered no `shareAudio` section.
- The client sends it whenever the list changes, as people come and go and as it sets volumes, and
  again after each `identify`, since a new participant starts with none.
- It is rate limited per user (`[rate_limits.frames.silence]` in `voice_server/src/limits.toml`).

## Forwarding

- Packets are forwarded as they arrive (str0m's RTP mode), never decoded. Each section a client
  receives has its own SSRC, with sequence numbers and timestamps rebased whenever the source it
  carries starts over (a new slot occupant, a source paused and resumed, a section resumed).
- Each packet is written with when its sender captured it: the time its RTP time falls at on the
  line fitted through the stream's last 20 sender reports (`SenderClock` in
  `voice_media/src/sender_clock.rs`), as a receiver connected straight to the sender fits it, since
  one report alone may pair the two times several milliseconds off (Chromium's microphone reports
  scatter by up to ±9 ms), placed on the server's clock by one pairing per participant of a sender
  time and its arrival (`on_server_clock` in `voice_media/src/thread.rs`). The pairing is the
  soonest any packet has arrived after its sending, so no packet is placed after its arrival. The
  server's sender reports to each receiver follow those times, so a receiver synchronizes a person's
  streams by them, whatever the network and the sender's encoders add to each. Before a stream's
  first sender report, its packets' arrival stands in.
- Payload types are mapped to the receiving connection's own. A packet in a codec the receiving
  connection's answers did not accept (H.264 to a client with no H.264 decoder) is not sent: its
  WebRTC would drop it as of an unknown payload type, and the link would carry it for nothing. A
  video section whose video arrives in such a codec says so in its `unplayable` (the codec, as
  `VideoCodec` names it), restated in a `sections` frame whenever that changes, once no offer is
  outstanding (`tell_unplayable` in `voice_media/src/thread.rs`); the next video in a codec it
  accepts clears it. The client says, in the video's place, what it is missing. A section's
  `unplayable` is `null` before any of its video has arrived, and absent from a voice server that
  predates it, which sends the video on regardless, and the client sees none of it.
- NACK and retransmission are per leg, video only. A retransmission from before a source began on a
  section is dropped. A sending stream resends from its last three seconds, up to 1,024 packets, and
  resends may be up to half of what it sends in a second (`RESEND_SHARE_CAP` in
  `voice_media/src/connection.rs`) before those still queued are dropped.
- Audio lost on its way to the server stays lost: str0m NACKs only a stream that has RTX, which
  browsers do not send for Opus. Opus's in-band FEC and the receiver's concealment cover it.
- The audio level and voice activity extensions are carried on.
- Bandwidth estimation is off on the server. Each sender's own estimate works from the
  transport-wide feedback the server returns.

## Codecs

Every connection offers:

- Opus for audio (10 ms minimum packet time, in-band FEC, DTX),
- on a call connection, VP8 then H.264 constrained baseline for video, each with RTX,
- on a capture connection, H.264 constrained baseline then VP8, each with RTX: H.264 is what the
  helper encodes and what a phone's hardware encoder makes of its screen, and VP8 is for a phone
  without a hardware H.264 encoder, whose WebRTC has no software one.

The server edits format parameters into its offers per section, where str0m sets them per connection
(`voice_media/src/sdp.rs`):

| Section                   | Parameters                                                           |
| ------------------------- | -------------------------------------------------------------------- |
| Sending `screenAudio`     | `stereo=1`, `sprop-stereo=1`, `usedtx=0`, `maxaveragebitrate=128000` |
| Receiving a share's sound | `stereo=1`, `sprop-stereo=1`                                         |

A receiver decodes each section by its own answer, which a browser and the platforms' WebRTC write
without the offer's `stereo=1`. Every client sets `stereo=1` on the share's sound's payload type in
its own answer before applying it (the web client's `stereoAnswer`, the call engine's
`voice_client::answer`; `spec/stereo_answer_vectors.json` holds them together), where no other
section of the answer has that payload type: sections bundled on one transport give a payload type
one configuration across all of them (RFC 8843 §7.1), so a share's sound offered under the payload
type its microphones also have is answered as written, and decoded in mono.

VP8 comes first, so a browser sending video sends VP8. See [design notes](design-notes.md#media).

## Mute and deafen

- Mute pauses the microphone at the server: nothing of it is forwarded, its levels stop, and the
  others are told it is paused (`sources`). A microphone asked for while muted starts paused.
- Deafen stops the audio slots and the shares' sound sent to the participant. A shared screen stays
  visible to a deafened participant.
- Mute never touches `screen` or `screenAudio`.
- Both are reported to the API server.
- Someone muted while speaking stops speaking at once (`speaking` to the call, and the report),
  rather than at the next interval. Nobody else's speaking changes.
- A `setState` that only mutes, deafens, or holds is never rate limited; one that lifts any of them
  is.

### Hold

A phone puts the call on hold while a phone call has its audio (CallKit's hold, Telecom's
`onSetInactive`), with `setState`'s `held`.

- Every source the participant sends is paused at the server, a camera and a share as well as the
  microphone, and one asked for while held starts paused. Nothing at all is sent to them: no audio
  slot, no share's sound, no video (`Command::SetHeld` on the media thread). When the hold ends,
  what they receive starts over, video on a keyframe.
- Their own mute and deafen stand beside it, unchanged, and apply again when it ends.
- Everyone in the call is told (`participantState`, and `held` on `ready`'s participants), and the
  API server through the `participantState` report and snapshots, so `VoiceParticipant.held` shows
  the hold to everyone who can see the channel, in the call or not, apart from a mute.
- Someone put on hold while speaking stops speaking at once, as a mute does.

### A moderator's mute

A moderator's mute (`VoiceCommand::Mute`; see [Moderation](moderation.md)) is a flag of its own
beside the participant's own mute.

- While it stands, their microphone stays paused, and a new one starts paused.
- A `setState` from their client changes only their own mute.
- The mute everyone is told of is either one: in `participantState`, `ready`, the reports, and so
  `VoiceParticipant.muted`.
- A moderator's unmute lifts only the moderator's. Someone who muted themself stays muted.

## Speaking

Each microphone and share sound carries its RFC 6464 audio level, which the server's offers ask for.
Over each 300 ms interval a source's levels are averaged; above -50 dBov it is speaking
(`voice_media/src/levels.rs`). A participant speaks while any of their sources does. A paused
microphone never speaks. The same levels fill the audio slots.

## State reports

- The `participantState` report carries `held` and `sharing_screen`. It is sent when a screen goes
  live or stops, as well as with mute, deafen, and hold changes, and after the join of a participant
  who replaced another socket's or joined muted by a moderator.
- `VoiceParticipant.held` and `.sharingScreen` follow it, so a client can mark who is on hold and
  who is sharing without being in the call. Each is published in the same event as the mute and
  deafen, to the same readers (`record_state`), and a snapshot that finds one wrong sets it right. A
  voice server that predates holds reports none, which records as not held.

## Resuming

A socket that closes without `leave` leaves its participant in the call for `RESUME_GRACE_SECONDS`
(twenty), media flowing.

1. The client opens a new socket and sends `resume {secret}` in place of `identify`, with the secret
   its last `ready` gave.
2. The server takes the participant back: the new socket's outbox replaces the old (any old socket
   still open is hung up), and it answers `ready` with a new secret. A secret is single use.
3. It restates each connection: its outstanding `offer` again, or, where none is outstanding, its
   `sections`.

- What happened while the socket was away (a kick, a grant change, a moderator's mute) applied to
  the participant at once, and is told in `ready`.
- A participant whose grace runs out leaves as one who left.
- `resume` is limited by address before the secret is looked up, so secrets cannot be guessed at
  speed. A secret that names no one waiting is a fatal `error`, and the client joins again.

## Rooms

A call is a room: on one media thread, created with the first participant and closed with the last.
Each step is reported. A new call goes to the media thread holding the fewest participants.

- Two joins that start a channel's call at once share the room the first of them made.
- A room closes the moment its last participant leaves. Whoever arrives while it is still being torn
  down waits until its end is reported, then starts the channel's next call. The API server never
  hears of the new session before the old one's end, and nobody is let into a room that is about to
  go.
- Offers and transfers are made under the room's lock with their participants checked present. One
  is either made before its people leave, and ended as they do, or refused.

### A media thread stopping

A media thread that stops stops the whole server (`Stopped::MediaThread`), as stopping it would:

1. Everyone is told the server is stopping, so their clients rejoin.
2. The process exits with an error for its supervisor to start it again.

A panic inside one connection's str0m calls is caught instead, and fails that connection alone
(`Internal`).

## Sockets and participants

- A user who joins again from another socket replaces their participant.
- What the replaced participant had in the call goes as it does when one leaves: its connections
  close, everyone is told it sends nothing (`sources`), its offers are withdrawn and its transfers
  end (both as `left`), and it stops speaking. No `participantLeft` is sent or reported, since the
  user is still in the call.
- The replacement's join is reported, and then its state (`participantState`): the API server keeps
  the record of someone already in the call as it is, and that record describes the socket replaced.
- A participant who leaves while speaking is reported as falling silent too (a `speaking` report
  only; the call's people drop them anyway), since the API servers may apply a speaking change after
  the leave it followed, and keep it for a rejoin
  ([Voice reports](voice-reports.md#a-change-before-the-join-it-follows)).
- A socket leaving takes out only the participant it made. The replaced socket closing never takes
  out its successor.
- Every frame from a socket acts through the participant it made or resumed (`Seat`: the channel,
  the user, and the connection). It is refused once that participant is gone. A socket never acts
  for its successor, nor in a later call in the same channel.
- A participant leaving by any path (removed by a moderator or a recheck, replaced, the server
  stopping, a failed connection, a resume grace run out) hangs its socket up, after the `kicked`
  frame saying why. Nothing is left open on a place in the call it no longer holds.

## Frames

### From the client

| Frame                                                                      | Meaning                                                                          |
| -------------------------------------------------------------------------- | -------------------------------------------------------------------------------- |
| `identify {token}`                                                         | First frame: the join token from the API server                                  |
| `resume {secret}`                                                          | First frame in place of `identify`: takes back a participant whose socket closed |
| `answer {connection, revision, sdp}`                                       | The answer to that revision's offer                                              |
| `send {source, external?}`                                                 | Asks to send a source; `external` sends it from the capture connection           |
| `stopSending {source}`                                                     | Ends one                                                                         |
| `watch {video: [{user, source}]}`                                          | The video the client shows, replacing what it watched                            |
| `setReceiving {mid, receiving}`                                            | Stops or resumes one received section, with no renegotiation                     |
| `silence {voices, shares}`                                                 | The people this client plays at nothing, replacing the lists before              |
| `restartIce {connection}`                                                  | Asks for an ICE restart in the next offer                                        |
| `setState {muted, deafened, held?}`                                        | The participant's own mute, deafen, and hold                                     |
| `offerFile`, `withdrawFile`, `acceptFile`, `transferSignal`, `endTransfer` | See [File transfers](../file-transfers.md)                                       |
| `leave`                                                                    | Leaves now, without waiting out the resume grace                                 |

### From the server

| Frame                                                                                                        | Meaning                                                                                                                        |
| ------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------ |
| `ready {session, user, participants, audioSlots, maxWatchedVideo, resume, offers, links, transfers}`         | The reply to `identify` and `resume`; each participant with what they send (`sources`)                                         |
| `offer {connection, revision, sdp, sections}`                                                                | An offer to answer, and what each of its sections carries                                                                      |
| `sections {connection, sections}`                                                                            | What each section carries, where no offer is outstanding: after a `resume`, and when a section's `unplayable` changes          |
| `sending {source}`                                                                                           | A source the client asked to send carries media at the server, and is sent on                                                  |
| `sources {user, sources}`                                                                                    | What a participant sends now, each source with whether it is paused                                                            |
| `slots {assignments}`                                                                                        | Whom the client's audio slots carry from now on, those that changed                                                            |
| `participantJoined`, `participantLeft`, `participantState`, `speaking`                                       | Who is in the call, their mute, deafen, and hold, and who speaks                                                               |
| `kicked {reason}`                                                                                            | The server closed the client's place: `kicked`, `replaced`, `serverStopping`, `accessLost`, `connectionFailed`, or `signedOut` |
| `grantsChanged {grants}`                                                                                     | What the client may now do; see [Rechecks and grants](rechecks.md#grants-change)                                               |
| `fileOffered`, `fileWithdrawn`, `transferStarting`, `transferSignal`, `transferEnded`, `transferLinkChanged` | See [File transfers](../file-transfers.md)                                                                                     |
| `error {detail, fatal, retryAfterSeconds?, refused?, source?}`                                               | A request not honoured, and for a `send` the source it asked for; the socket stays open unless `fatal`                         |

Each frame type's rate limits are in `voice_server/src/limits.toml` (see
[Frame rate limits](voice-server.md#frame-rate-limits)).
