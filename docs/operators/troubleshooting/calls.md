# Calls

## Nobody can join a call

People see "No voice server can take a call right now". No voice server is enabled, has room, and
reported within `[voice] offer_silence_seconds`.

The dashboard's Server fleet tab shows each voice server's last report. Check that the voice server:

1. is running;
2. reaches NATS, with the token, or as its own user with the permissions
   [Step 6: Voice servers](../installing/6-voice-servers.md#give-it-a-nats-user) lists. NATS logs a
   `Publish Violation` or a `Subscription Violation`, naming the subject, for anything else;
3. has the `id` the registry gave it (see
   [A voice server shows as Silent](#a-voice-server-shows-as-silent-though-it-is-running)).

An API server logs one of these for a report about another voice server's calls:

- `a voice report on a subject it does not belong on was dropped`
- `a voice report about what is not that server's was dropped`

## A voice server shows as Silent though it is running

Or it stops at startup saying `this voice server's id is not registered`.

**Means:** its `id` in `voice_server.toml` (or `ASPEN_VOICE_SERVER_ID`) is not the id the deployment
registered it under. It was:

- copied from another deployment,
- kept from before the database was recreated, or
- kept after the server was removed and registered again, which gives it a new id.

Its reports name an id no registered server has, so they are dropped. The Server fleet tab lists the
id it reports as under **Voice servers that are not registered**, and the API servers log
`a voice server whose id is not registered is reporting`.

**What to do:**

1. Set `id` to the registered server's id (`voice-servers list`, or the ID column of the Server
   fleet tab).
2. If it has a NATS user of its own, change the id in that user's permissions to match.
3. Restart it.

A voice server checks its id each time it starts and stops when it is wrong. So one that keeps
running unregistered was removed while it ran, or its API servers are older than it.

## People join a call but hear nothing

Signalling works but media does not flow. Either:

- the media ports are closed: UDP and TCP, `[rtc] min_port` and one more for each further media
  thread, as the startup log's `media listening` lines give them; or
- `[rtc] announced_address` is not the address clients can reach. Behind NAT it must be the public
  one.

A connection that has not connected within thirty seconds ends, so such people are taken out of the
call and their clients join again, over and over.

When only some people are affected, or calls take seconds to connect, check each family apart: the
startup log has one `media listening` line for each family the server announces.

- The media ports are open over IPv4 but not IPv6 (or the other way). A client with both tries both
  and uses the one that answers; one with only the closed family hears nothing.
- The announced IPv6 address is a temporary one that has since changed. Set the stable one in
  `[rtc] announced_address`.
- To take a family out of calls while you fix it, name the other alone: `ip = "0.0.0.0"`.

## A voice server's snapshot repaired the record of a call

The log warns that a voice server's snapshot repaired the record of a call, or that a voice server
no longer holds a call recorded on it.

**Means:** some of that voice server's reports never reached an API server. Either NATS was
unreachable or restarted, or a report kept failing (an `ERROR` line says which).

- The record is right again.
- Someone who appeared missing from, or stuck in, a call for up to a minute was this.
- Warnings that keep coming mean the voice server's link to NATS keeps dropping.

## People show in a call on a voice server that died

A voice server stopped (its machine went down, say) while it held calls. The dashboard's Server
fleet tab shows it silent.

**Means:** the API servers keep each call on record until something tells them it ended, and a dead
server tells them nothing. The log says `ending a call whose voice server stopped reporting`, once
for each call, as they are ended:

- within a second or two of the call's own people giving up on reaching it (twenty seconds after
  losing it), when the API server probes the voice server over NATS and it does not answer. The log
  says `a voice server a client could not reach did not answer its probes` first;
- within a second or two of someone asking to join the channel, once the server has been silent for
  `[voice] offer_silence_seconds` (a minute);
- otherwise by the reaper, after `[voice] session_silence_seconds` (fifteen minutes).

A voice server that is running but whose NATS user cannot answer probes (`aspen.voice.probe.{id}`
and `allow_responses: true`, see
[Step 6: Voice servers](../installing/6-voice-servers.md#give-it-a-nats-user)) has its calls ended
this way too, the first time a client cannot reach it, and is offered again from its next load
report.

The people of an ended call are sent to rejoin on another voice server. Nothing needs doing unless
no other voice server takes calls.

## A voice server was suspended

The log says `voice server suspended after failures from distinct users`, and the dashboard shows it
suspended.

**Means:** `failure_threshold` of this deployment's people failed to start a call on it within
`failure_window_seconds`. Each of them:

- was sent to it by a join offer moments before, and
- had not joined a call there lately.

A report from anyone else, a bot, or someone from another deployment does not count.

**What to do:**

- It takes calls again on its own after `failure_window_seconds`.
- Fix the cause meanwhile, usually its TLS proxy or its ports.
- Enabling it in the dashboard, or `voice-servers set <name> --enabled true`, ends the suspension at
  once.

The last server taking calls is never suspended. The log says
`voice server left taking calls despite failures` instead.
