# The voice server process

`voice_server/` is the media process: a selective forwarding unit on str0m. Each participant uploads
once and the server forwards to everyone else. Its media runs on media threads (`voice_media`), its
signalling and rooms on Tokio; the signalling is in [Signalling and media](signalling.md).

## Where it lives

| Piece                                         | Code                                                                            |
| --------------------------------------------- | ------------------------------------------------------------------------------- |
| What it serves, started                       | `voice_server::VoiceServer` (`voice_server/src/lib.rs`)                         |
| Listener                                      | `serve` in `voice_server/src/main.rs`                                           |
| Its link to the API servers                   | `voice_server::Link` (`voice_server/src/reporter.rs`)                           |
| Media threads                                 | `voice_media/` (`Media::start`, `src/thread.rs`, `src/net.rs`)                  |
| Synthetic peer                                | `voice_media::peer` (feature `peer`)                                            |
| Metrics                                       | `voice_server/src/metrics.rs`, names in `aspen_metrics::voice`                  |
| Rate limits                                   | `voice_server/src/limits.rs`, built-in values in `voice_server/src/limits.toml` |
| Socket outbox                                 | `voice_server/src/outbox.rs`                                                    |
| Token keys                                    | `voice_server/src/token_keys.rs`                                                |
| Capacity estimate                             | `voice_server/src/capacity.rs`                                                  |
| Seat claims                                   | `SeatCounts`                                                                    |
| Shared limit format, GCRA, trusted-proxy rule | `limits/` (`aspen_limits`)                                                      |

## HTTP endpoints

| Endpoint      | Use                                                      |
| ------------- | -------------------------------------------------------- |
| `GET /health` | Health check clients measure latency against. CORS open. |
| `GET /ws`     | The signalling socket                                    |

## Running it

- `cargo run -p voice_server`
- `cargo run -p voice_server -- --gen-signal-schema` writes `voice_signal_schema.json` (gitignored):
  the JSON Schema of every signalling frame, for the client's code generator.

## Configuration

It reads `voice_server.toml` from the working directory (gitignored). `ASPEN_VOICE_SERVER_`
environment variables override it, using `__` for nesting.

| Key                                               | Meaning                                                                                                                                                                        |
| ------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `id`                                              | The server's row in the registry                                                                                                                                               |
| `token_secret`                                    | Only while upgrading (see [Join tokens](join-tokens.md#shared-secret-tokens)). Refused when it is the development value or shorter than 32 bytes, unless `development` is set. |
| `development`                                     | Allows a weak `token_secret`                                                                                                                                                   |
| `nats_url`                                        | The NATS address                                                                                                                                                               |
| `[nats_user]`                                     | This server's own NATS user (see [NATS users](voice-reports.md#nats-users)), or `nats_auth_token` instead                                                                      |
| `[nats]`                                          | TLS to NATS (`[nats.tls]`)                                                                                                                                                     |
| `listen_addr`                                     | HTTP listen addresses, one or a list; `0.0.0.0:9001` and `[::]:9001` by default                                                                                                |
| `media_threads`                                   | Media threads, each at most one core; one per logical CPU by default. See [Media threads](#media-threads)                                                                      |
| `[rtc]`                                           | Media interfaces `ip`, their `announced_address`es, `min_port` (the first thread's port, 40000) and `max_port` (the highest a thread may take, 40999), and `upload_mbps`       |
| `[metrics]`                                       | `enabled` and `listen_addr` (`127.0.0.1:9465`); see [Metrics](#metrics)                                                                                                        |
| `[transfer]`                                      | STUN and TURN for file transfers (see [File transfers](../file-transfers.md))                                                                                                  |
| `[rate_limits]`                                   | Laid over `limits.toml` the way the API server's are                                                                                                                           |
| `trusted_proxies`                                 | Proxies whose forwarded address is honoured                                                                                                                                    |
| `max_connections`                                 | See [Connections](#connections)                                                                                                                                                |
| `max_pending_sockets_per_ip`, `max_message_bytes` | See [Sockets](#sockets)                                                                                                                                                        |
| `max_seats_per_user`, `max_participants_per_call` | See [Seats and connections](#seats-and-connections)                                                                                                                            |

### The announced address

The announced address is what goes into ICE candidates. `RtcConfig::media_addresses` pairs each
interface of `[rtc] ip` with one, as a `MediaAddress`.

- `ip` holds at most one address of each family, and `announced_address` at most one address of each
  family and one host name.
- An interface announces the `announced_address` of its family, else the host name, else itself. An
  unspecified interface (`0.0.0.0`, `::`) with neither announces the address the host reaches the
  internet from in that family (`local_ip_address`), unless that is loopback or link-local.
- A host name is looked up once, before the media threads start, for an address of the interface's
  family (`MediaAddress::resolved`). One with no address of that family stops the server.
- Set it for a server behind NAT.
- **It must never be a loopback address.** The server refuses to start with one. Firefox does not
  pair its own host candidates with a loopback peer, so signalling would succeed and media would
  never flow.

### IPv4 and IPv6

Left unset, `listen_addr` and `[rtc] ip` name every interface over both families.

| Listener            | Per family                                                                                                                            |
| ------------------- | ------------------------------------------------------------------------------------------------------------------------------------- |
| HTTP and signalling | One TCP listener for each `listen_addr`; `serve` accepts from them in turn                                                            |
| Media threads       | A UDP socket and a TCP listener on each media address, so every connection has candidates of both families and the client's ICE picks |
| STUN and TURN       | One UDP socket for each media address; see [File transfers](../file-transfers.md#stun-and-turn)                                       |

- Every IPv6 socket takes IPv6 alone (`aspen_sockets`). A port then has an IPv4 and an IPv6 socket,
  and a client's address is never an IPv4-mapped one.
- A family the settings name must work: an `ip` that cannot be bound or has nothing to announce, or
  a `listen_addr` that cannot be bound, stops the server.
- A family only the defaults name is left out, with a log line, when the machine lacks it
  (`aspen_sockets::family_missing`, or no address to announce). Any other failure to bind, a port in
  use for one, stops the server.

## Media threads

`voice_media` runs `media_threads` threads, named `aspen-media-0` onwards. Each holds the str0m
connections of the calls given to it; every participant of a call is on its call's thread, so
forwarding never crosses threads. A new call goes to the thread holding the fewest participants
(`Media::assign`), each thread counting its own as they join and leave, and stays there; the server
reports nothing of this to the API server, since a server under its capacity always has a thread
with room.

| Per thread  | What                                                                                                  |
| ----------- | ----------------------------------------------------------------------------------------------------- |
| Port        | `[rtc] min_port` plus the thread's index, over UDP and TCP, on every media address                    |
| UDP         | One socket per media address, asking for 4 MiB of buffer each way (`UDP_BUFFER_BYTES`)                |
| TCP         | One listener per media address; each accepted stream carries ICE, DTLS, and SRTP framed per RFC 4571  |
| Connections | Every participant's call connection, and their capture connection while the game capture helper sends |

- An operator opens as many ports as there are threads, over UDP and TCP, not a range sized to
  people. The server refuses to start when `min_port` to `max_port` holds fewer ports than threads,
  and when a port cannot be bound.
- The server warns at startup when the kernel gives a UDP socket less buffer than it asked for
  (`net.core.rmem_max`): a burst of joins (many DTLS handshakes at once) would drop packets.
- A thread waits in `poll` on its sockets, a waker the rooms write to with each command, and the
  earliest timeout any connection wants, kept in a heap so that a pass wakes only those due. A pass
  reads and writes only the TCP streams the wait found ready, so idle streams cost it nothing; on
  Linux the streams are in an epoll set whose one descriptor the wait polls (`StreamReadiness` in
  `voice_media/src/net.rs`), so the wait costs nothing per stream either.
- A pass reads at most `UDP_DATAGRAMS_PER_PASS` (256) datagrams from each socket, then handles
  commands, timeouts, and the speaker levels' interval before reading on. A thread whose datagrams
  arrive as fast as it can handle them still moves slots, answers offers, and keeps its connections'
  timers; one reading until its socket was empty would do none of these while media came in.
- A datagram goes to the connection its source address was paired with, or, the first time, to the
  one whose ICE username fragment its STUN request names, found in a map rather than by a scan. A
  connection is paired with at most `MAX_ADDRESSES_PER_CONNECTION` (32) UDP addresses; a new one
  past that takes the place of the address it last had a packet from longest ago, so the path a
  client uses stays paired however many ports it checks from. A TCP stream's address stays paired
  while the stream is open, the streams being held to their own share below. str0m's ICE agent keeps
  a candidate and a pair for each address too: at most 100 pairs, the one checked on longest ago
  going for a new one, and a candidate for each pair, so a connection's str0m state is bounded
  however many addresses its client checks from. This is the fork's own change, tested in the fork;
  `voice_media`'s `a_client_that_vanishes_after_many_ports_is_failed_on_time` holds that such a
  client is still failed once it goes.
- TCP streams are bounded:
  - `MAX_TCP_STREAMS` (4,096) per thread. A full thread takes a new stream in place of its oldest
    unidentified one (one no connection has taken a packet of), and refuses it only when every
    stream has identified.
  - `MAX_UNIDENTIFIED_PER_SOURCE` (256) unidentified streams per source, an IPv4 address or an IPv6
    /64; one more is closed as it is accepted. The cap is generous so that callers behind a carrier
    NAT are never turned away; see [design notes](design-notes.md#media-threads-and-str0m).
  - One whose client falls 1 MiB behind is dropped, and one still unidentified after
    `TCP_UNIDENTIFIED_SECONDS` (ten) is closed.
  - A stream a connection has taken a packet of is that connection's, and is closed when the
    connection is removed. A connection holds at most `MAX_TCP_STREAMS_PER_CONNECTION` (eight),
    counting only its own, so unidentified streams from the same address use none of them; one more
    closes the one whose packet it took longest ago. A client opens a stream to each TCP candidate
    from each of its addresses and another as it moves network, and the stream it moved from may
    stay open with nothing on it.
  - A listener whose accept fails, as when the process is out of file descriptors, is left out of
    the thread's wait for 10 ms, doubling to at most a second while it keeps failing
    (`aspen_sockets::AcceptBackoff`, which both servers' HTTP listeners also follow), so the thread
    goes on with its calls meanwhile. The failure is logged at most once a minute, with a count, as
    is a datagram whose parse panics str0m.
- str0m runs in RTP mode with ICE lite, its DTLS and SRTP through AWS-LC. The voice server links no
  OpenSSL. A connection's ICE credentials and str0m's other ids come from AWS-LC's generator, the
  crypto provider's, and str0m is built without a fallback: a process with no generator installed
  fails its connections rather than draw them from a weaker source.
- Every call into str0m for a connection, its making and its parse of an answer included, is guarded
  (`catch_unwind`): a panic there drops that connection alone (`Failure::Internal`), and a join it
  fails leaves nothing behind, so the participant may join again. str0m's parse of each datagram
  received, which reads a STUN message whole before any connection is known to be its, is guarded
  too: a panic there drops the datagram. Since anyone can cause that panic with each datagram, the
  panic hook passes over it (`voice_media::panics`) but for one a minute, which it logs, with the
  count since, before the hook the process installed writes its message and place as for any panic;
  `voice_server` and `aspen-ul` both wrap their hooks by `install_panic_hook`. A panic in a
  connection or its making is logged each time, since it ends that connection, and so happens once
  for each. Anything else that ends a thread stops the server (`Stopped::MediaThread`; see
  [Signalling](signalling.md#a-media-thread-stopping)).
- The transport-wide feedback str0m sends reports at most 65535 packets, and leaves out a sequence
  number that would extend back past the first (`TwccRecvRegister`), so no numbering a peer sends
  makes a report, or the time and memory spent on it, grow past that. These are upstream's fixes,
  picked into the fork ahead of a release (`Cargo.toml`); `voice_media`'s
  `a_long_loss_early_in_a_connection_holds_up_no_one_else` holds them. A connection whose peer
  agreed no transport-wide feedback records nothing of the packets it receives, even those carrying
  the sequence number, since no report would ever take them. In a report the peer sends, str0m
  passes a run of lost packets in one step, so the time a report takes is bounded by its bytes
  rather than by the thousands of packets two bytes of it can claim. These two are the fork's own
  changes, tested in the fork.
- A NACK queues a resend of a packet at most once, only while the packet is in the resend cache, and
  not again within a round trip of its last resend. Queued resends go out before any new packet, so
  the queue never holds more than the cache. The round trip keeps one packet from being resent twice
  for one request; the share of resends, judged before each one, bounds the bytes, however short the
  round trip the peer's reports claim. Once a round trip, and the queue's index by sequence number,
  are upstream's fixes picked into the fork; judging each resend is the fork's own, tested in the
  fork.
- The rollover counter of each SSRC an authenticated packet arrives on is kept, so a source that
  moves back to an SSRC it left decrypts as before. An SSRC a receive stream holds (as its main,
  repair, or previous one) is always kept; of the others, 64 are, a new one taking the place of the
  one updated longest ago. This is the fork's own change, tested in the fork
  (`tests/early-rtx-padding.rs`).
- A mid's receive streams are those the peer's latest description names: a stream whose SSRC it no
  longer names is taken over by one it newly names, or removed. A packet of a stream's previous
  SSRC, arriving after the stream moved to a new one, is dropped rather than made a second stream.
  Each description also sets a stream's repair SSRC and whether it is NACKed, a stream it names
  again among them, and a repair SSRC it no longer names is no longer looked up. A mid holds at most
  16 receive streams (`MAX_RX_STREAMS_PER_MID`), a new one past that taking the place of the one
  that received last longest ago. str0m walks every receive stream on every input, so their number
  is kept to what the peer sends now, however often it renegotiates. These are the fork's own
  changes, with their tests in the fork (`tests/rx-stream-bounds.rs`). `voice_media`'s
  `a_camera_and_a_share_turned_on_and_off_forty_times_still_reach_a_watcher` moves a watcher's
  section to new SSRCs forty times, and its str0m client holds one receive stream for it at the end.
- An answer past what clients send for the largest call is refused as a bad one
  (`Failure::BadAnswer`), its limit and count logged: at most 256 attributes in the session part and
  in each section, 16 SSRCs in a section, and 128 candidates in the session part and the sections
  together (`MAX_ANSWER_*` in `connection.rs`). Chromium and Firefox answer the largest call's
  offer, 70 sections, with at most 33, 2, and 4. str0m makes a receive stream for each SSRC an
  answer names, and keeps every candidate for as long as the connection lasts. An answer longer than
  128 KiB (`MAX_ANSWER_BYTES`) is refused before it is parsed, which also bounds its number of
  sections, and only an answer to the offer outstanding is parsed: the largest call's answer is 57
  KB, and str0m takes about 40 ms of the thread to parse 256 KiB of attributes.
- The rooms command a thread (`voice_media::Command`) and hear back from it (`voice_media::Event`):
  offers, a connection up or failed, a source's first media, speaking, and slot assignments.

## Connections

| Limit                 | Value       | Effect                                                                                            |
| --------------------- | ----------- | ------------------------------------------------------------------------------------------------- |
| `max_connections`     | 10,000      | Connections held at once. More wait in the listen backlog until one closes.                       |
| `HEADER_READ_TIMEOUT` | ten seconds | Time to send each request's headers. Connections that send nothing or trickle headers are let go. |

## Address limits

- `GET /health` and opening `GET /ws` are limited per address, honouring `trusted_proxies`.
- A refusal is `429` with `Retry-After`.
- The server warns at startup when it listens on loopback (behind a proxy on its own machine) and
  trusts no proxies, since every client would then share the proxy's address.

## Sockets

| Limit                        | Value                | Effect                                                                                             |
| ---------------------------- | -------------------- | -------------------------------------------------------------------------------------------------- |
| `max_pending_sockets_per_ip` | eight                | Sockets an address may hold that have not identified                                               |
| `max_message_bytes`          | 256 KiB              | Largest message                                                                                    |
| `OUTBOX_BYTES`               | 8 MiB                | Frames waiting to be written to one socket. A socket whose client falls that far behind is closed. |
| `MAX_SIGNAL_BYTES`           | 32 KiB               | Largest transfer signal                                                                            |
| Ping                         | every thirty seconds | A socket heard nothing from (pongs included) for a minute is closed                                |
| Closing                      | five seconds         | Time a closing socket gets to write what is queued                                                 |

- The rooms queue frames without waiting on the socket. The outbox counts bytes since frames differ
  in size.
- Frames are compressed with permessage-deflate (RFC 7692, `yawc`) where the client offers it, which
  every browser does: an offer deflates to about a ninth. Neither side keeps deflate state between
  messages, a socket borrows what it compresses with from one pool for the server (`DeflatePool`,
  one per logical CPU), and frames under 256 bytes go as they are (`COMPRESS_FROM_BYTES` in
  `voice_server/src/signalling.rs`). `max_message_bytes` bounds a message after it is inflated as
  well as before.
- `transferSignal`'s burst of sixty keeps one sender's frames well inside another's outbox.
- A participant whose socket closes without `leave`, closed by either side, stays in the call for
  the resume grace (see [Resuming](signalling.md#resuming)).

## Frame rate limits

Each signalling frame type, and every frame together as `any`, is limited per `user`, `ip`,
`channel` (the call), or `global`. The counters are in process, since every client of a call talks
to this one server.

- A refused frame is dropped with a non-fatal `error`. It says how long to wait, in its text and as
  `retryAfterSeconds`, and names the frame's type as `refused`. Every non-fatal `error` answering a
  frame names it this way.
- A refused `identify` is a fatal `error`, named the same way.
- A frame that is a JSON object but none this server knows (a type, or a value in a known type, that
  a newer client sends) is answered the same way: a non-fatal `error` naming its `type` as
  `refused`, and the socket stays open. It counts toward `any` alone. Before `identify`, and for
  text that is not a JSON object or a binary message, the socket is closed.
- The limits let someone moving from call to call join a dozen times back to back, and every two
  seconds or so after that, as the API server's limit on join offers does.
- `answer` is limited by `any` alone. A connection has one offer outstanding, an answer to any other
  revision is let be before its SDP is read, and a refused answer would leave its offer unanswered
  until `ANSWER_TIMEOUT` failed the connection and dropped its caller, since no client sends an
  answer again.
- `resume` is limited by address alone, before its secret is looked up, so secrets cannot be guessed
  at speed. A refused `resume` is a fatal `error`.

| Frame          | Built-in limit, per user unless named                                   |
| -------------- | ----------------------------------------------------------------------- |
| `any`          | 50 a second, bursts of 400                                              |
| `identify`     | 30 a minute, bursts of 12                                               |
| `resume`       | 30 a minute per address, bursts of 10                                   |
| `watch`        | 120 a minute, bursts of 30: each change of what is watched renegotiates |
| `send`         | 40 a minute, bursts of 20                                               |
| `stopSending`  | 30 a minute, bursts of 10                                               |
| `setReceiving` | 600 a minute, bursts of 100: it changes forwarding alone                |
| `restartIce`   | 20 a minute, bursts of 6                                                |
| `setState`     | 40 a minute, bursts of 20, counting only what unmutes or undeafens      |

The file transfer frames' limits are in `limits.toml` beside these, which documents each.

### Muting is never limited

- A `setState` that mutes or deafens and lifts neither (`Rooms::quietens`) is never limited.
  Nothing, a flood of others' frames included, can keep someone's microphone open after they closed
  it.
- Only unmuting and undeafening count, per `user` alone. Each mute must be undone before it can be
  repeated, so that bounds both.
- The client disables its microphone's track the moment the user mutes, and shows them unmuted only
  once the server's `participantState` says so.

## Seats and connections

Every participant holds a connection on a media thread, so how many one account holds is bounded.

- A participant sends at most one of each source (microphone, camera, screen, screen audio),
  independently of rate.
- A participant holds one call connection, and one capture connection while the helper sends for
  them.
- What one participant receives is bounded whatever the call's size: at most `AUDIO_SLOTS` (16)
  audio slots, and at most `MAX_WATCHED_VIDEO` (25) watched videos, a watched screen's sound beside
  it.
- A user is in at most `max_seats_per_user` (two) calls on a server at once (`SeatCounts`). Each
  participant holds a claim and passes it to whoever replaces them from another socket, so joining
  the same call again takes no more.
- A call holds at most `max_participants_per_call` (500).
- A join refused by either limit ends the room it started.

The API server does not count seats itself. Its record of who is in which call follows the voice
servers' reports, so the voice server is where the count is exact.

### Timeouts

| Limit             | Value          | Effect                                                                               |
| ----------------- | -------------- | ------------------------------------------------------------------------------------ |
| `ANSWER_TIMEOUT`  | ten seconds    | An offer unanswered this long fails its connection                                   |
| `CONNECT_TIMEOUT` | thirty seconds | A connection whose ICE and DTLS have not completed this long after it was made fails |
| Resume grace      | twenty seconds | A participant whose socket closed without `leave` waits this long to be resumed      |

A failed call connection takes its participant out of the call (`connectionFailed`), and their
client rejoins; a failed capture connection stops what the helper sends. See
[Signalling](signalling.md#a-connection-failing).

## Metrics

Served by `[metrics]` on a listener of its own (`127.0.0.1:9465`), sampled every
`aspen_metrics::SAMPLE_INTERVAL`:

| Metric                                                                                              | What                                                                       |
| --------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------- |
| `aspen_voice_rooms`                                                                                 | Calls on this server                                                       |
| `aspen_voice_participants`                                                                          | Participants on the media threads                                          |
| `aspen_voice_connections`                                                                           | Peer connections: one per participant, one more per capture helper sending |
| `aspen_voice_sections`                                                                              | Media sections across every connection: sent, audio slots, watched video   |
| `aspen_voice_media_thread_cpu_seconds`                                                              | CPU seconds each media thread has used, by `thread` (`aspen-media-N`)      |
| `aspen_voice_frames_total`                                                                          | Signalling frames handled, by `kind`                                       |
| `aspen_voice_frames_refused_total`                                                                  | Frames refused for going too fast, by `kind`                               |
| `aspen_voice_http_refused_total`                                                                    | HTTP requests refused for going too fast, by `route`                       |
| `aspen_voice_rate_limits_suspended`                                                                 | 1 while a suspension of the rate limits is in force                        |
| `aspen_voice_transfers`, `aspen_voice_relayed_bytes_total`, `aspen_voice_relay_dropped_bytes_total` | File transfers; see [File transfers](../file-transfers.md)                 |

The census is counted by each media thread (`Command::Census`); a thread's CPU time is read from its
entry under `/proc/self/task`. jemalloc's figures (`aspen_memory_*`) are exported as on the API
server.

## Capacity

`voice_server estimate-capacity` gives the `capacity` to register the server with. It reads only the
media settings, so it runs on a machine not yet set up as a voice server.

1. It reads the hardware: cores and any cgroup CPU quota, memory and any cgroup limit, and the
   bandwidth out (`--link-mbps`, else `[rtc] upload_mbps`, else the default route's link speed).
2. It reads `media_threads`, each at most one core, and warns when there are fewer than cores.
3. It measures on this CPU, on a media thread of its own on loopback, for a few seconds each: audio
   streams (calls of six, each microphone forwarded to the five others), video streams (calls of
   six, one sharing a screen the others watch), and whole calls of the shape. The participants are
   `voice_media::peer` clients in the same process, each a full WebRTC connection (ICE, DTLS, SRTP
   both ways, RTCP); only the media thread's CPU time and allocations are counted.
4. It reports the smallest of the CPU, memory, and bandwidth limits after a safety margin, and the
   largest call one media thread holds, since a call lives on one thread.

It stops without a figure when a measurement finds the media thread used no CPU time: its time is
read from the thread named `aspen-media-…` under `/proc/self/task`, and a cost of nothing would
leave CPU out of the limits. It warns when fewer than 95% of a calibration's packets arrived.

The call shape is given by flags: `--call-size`, `--screen-share`, `--audio-kbps`, `--screen-kbps`,
`--margin`, `--link-mbps`, `--calibration-seconds`, `--json`.

### Synthetic H.264

A video section forwards nothing until it has seen a keyframe, which the media thread recognises by
an IDR slice or a sequence parameter set (`voice_media/src/keyframe.rs`). The synthetic peer, which
the calibration, the bench, and the tests send with, leads each second's keyframe with an SPS and a
PPS, as an encoder does.
