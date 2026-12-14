# Step 6: Voice servers

Each voice server is its own machine (or container) with its own `voice_server.toml`.

## Register it

1. On the machine that will run it, measure its capacity:

   ```
   voice_server estimate-capacity
   ```

   This reads the machine's cores (and any container CPU quota), memory (and any container limit),
   network, and `media_threads`. It then measures what forwarding costs on this CPU: for a few
   seconds each, a media thread of its own carries calls of simulated people over loopback, first
   audio streams, then video streams, then whole calls of the size it assumes (six people, a fifth
   of them sharing a screen with its sound). From the CPU time and memory that thread used, it works
   out how many people each of CPU, memory, and bandwidth out holds, keeps back 30% of each, and
   prints the smallest as the capacity. It also prints the largest call one media thread holds.
   `--call-size`, `--screen-share`, `--audio-kbps`, `--screen-kbps`, and `--margin` change what it
   assumes, and `--json` prints it all as JSON.

   The measurement runs beside whatever else the machine is doing. Run it before starting the voice
   server, or the server's calls skew it.

   It reads the network card's speed, which is not the internet connection's. On a machine at home,
   or anywhere the connection is slower than the card, run a speed test on the machine, and give its
   upload as `[rtc] upload_mbps` in `voice_server.toml` (or `--link-mbps`) before measuring. Each
   participant takes about 3 Mbit/s of upload when everyone sends video.

   It prints no capacity when it cannot measure its media thread's CPU time, which it reads from
   `/proc/self/task`: run it where `/proc` is mounted and readable. It warns when fewer than 95% of
   its packets arrived, since the measuring thread was then short of CPU and the estimate may be
   high, and when `media_threads` is below the number of cores.

2. Where an API server runs, register it:

   ```
   aspen-chat-server voice-servers add voice-1 --url https://voice-1.chat.example.org --capacity 120
   ```

   It may be run again with the same arguments, so a deployment script can run it every time. The
   dashboard registers servers too. The address must be `https`; a plain `http` one is taken only on
   the API server's own machine (`localhost` or a loopback address), and only by a deployment whose
   `public_url` is `http` too.

3. Note the id it prints. It prints the id, the line to put in `voice_server.toml`, and the entry
   for the voice server's NATS user ([below](#give-it-a-nats-user)), like this:

   ```
   voice-1  https://voice-1.chat.example.org  capacity 120  id 01a11de4-6cd9-7023-a882-a62812d5d6b9

   Give the voice server this id in voice_server.toml (or ASPEN_VOICE_SERVER_ID):

       id = "01a11de4-6cd9-7023-a882-a62812d5d6b9"

   Give it a NATS user of its own, allowed only what it needs: add this to the users of NATS's authorization, …

       { user: "voice-1", password: "PASSWORD", permissions: {
           publish: { allow: [
             "aspen.voice.report.*.01a11de4-6cd9-7023-a882-a62812d5d6b9",
             …
   ```

### The id

- The id is how the deployment tells its voice servers apart. The voice server reports as that id,
  join tokens name it, and its NATS user (below) may publish only on subjects naming it.
- `voice-servers list` shows every server's id again. So does the dashboard's Server fleet tab, with
  the **ID wizard** on in the app's settings, or whenever a voice server reports under an id that is
  not registered.
- The id never changes for as long as the server stays registered, so it is written once.
- **A server removed and registered again gets a new id.** Its `voice_server.toml` and NATS user
  must be given it.
- To choose the id yourself, give `voice-servers add` a UUID with `--id`. See
  [The voice server's id](../configuration/voice.md#the-voice-servers-id).

## Configure it

Give the voice server its id and NATS, in `voice_server.toml`:

```toml
id = "…"
nats_url = "nats.internal:4222"
listen_addr = "127.0.0.1:9000"

[nats_user]
user = "voice-1"
password = "…"

# The TLS proxy in front (below) is on this machine. Without this every client has the
# proxy's address, and the limits each address has apply to everyone together.
[rate_limits]
trusted_proxies = ["127.0.0.1"]

[rtc]
announced_address = ["203.0.113.10", "2001:db8::10"]
min_port = 40000
max_port = 40999
```

## Give it a NATS user

Give each voice server a NATS user of its own that may do no more than a voice server does. **Do not
give it the token the API servers use:** whoever holds that token can read and write every event of
the deployment, and a voice server runs on a machine people send media to.

NATS then signs everyone in as a user, so the API servers need one too. In `aspen.toml`, replace
`nats_auth_token` with:

```toml
[nats_user]
user = "aspen"
password = "…"
```

Start NATS with a configuration naming both. `voice-servers add` printed the entry for that voice
server's user, with every permission it needs and no more: put it in `users`, with a password of
your own in place of `PASSWORD`. For a server registered before, `voice-servers add` again with the
same name and address prints it again.

```
jetstream {}
authorization {
  users = [
    { user: "aspen", password: "…" }
    # The entry voice-servers add printed for each voice server.
  ]
}
```

These permissions let the voice server:

| Permission                                                           | Lets it                                                                                                  |
| -------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| `aspen.voice.report.{lane}.{id}`, `aspen.voice.speaking.{lane}.{id}` | Publish its own reports.                                                                                 |
| `aspen.voice.command.{id}`                                           | Receive its own commands.                                                                                |
| `aspen.voice.probe.{id}`, `allow_responses: true`                    | Answer the API servers' probes, sent when a client says it could not reach the server.                   |
| `KV_aspen_rate_limits` subjects                                      | Follow a suspension of rate limits (the key-value bucket `aspen_rate_limits`).                           |
| `aspen.voice.token-key`                                              | Ask the API servers for the public half of the key they sign join tokens with.                           |
| `_INBOX_voice.{id}`                                                  | Receive the replies to its own requests. It asks for them under this prefix, not NATS's shared `_INBOX`. |

A voice server still given `nats_auth_token` works, and warns at startup.

A voice server whose NATS user lacks the probe permissions cannot answer a probe, so the first
client to report it unreachable has it taken out of offers and its calls ended until its next load
report, though it was running.

### The join token key

- The first API server to start makes the key and keeps it in the database. No secret needs copying
  to a voice server.
- A voice server can check the tokens that let people into calls, but never make one.
- A voice server that cannot reach an API server at startup keeps asking every few seconds, and
  turns joins away until one answers.

### Reports from voice servers

The API servers apply a report only when:

- it came on a subject naming the server it is about, and
- the call or channel it is about is that server's.

So a voice server taken over can misreport its own calls and no one else's.

It can still cause some trouble beyond its own calls. NATS lets a request name any subject for its
reply, so it can have NATS publish its own answers on the API servers' subjects:

- making every API server reload its plugins or redo background passes;
- replacing a suspension of rate limits with a value that is not read.

It cannot make anything it says believed that way. The API servers refuse to answer anywhere but the
asking server's own inbox, and log `refused to answer a request for the join token key` when one
tries. **That log line means that voice server is compromised.** Firewalling NATS from everything
but the deployment's own machines remains the main defence (see
[Network exposure](network-exposure.md)).

## Open its ports

Clients reach a voice server in three ways, and all must be open to them:

| Traffic                          | Protocol and port                                                             | Notes                                                                                            |
| -------------------------------- | ----------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------ |
| Signalling and the latency check | HTTPS: `GET /health` and the WebSocket `GET /ws`                              | Through a TLS proxy (below).                                                                     |
| Media                            | UDP and TCP, `[rtc] min_port` and one port more for each further media thread | Clients send media to `announced_address`, over IPv4 or IPv6, and over TCP where UDP is blocked. |
| File transfers                   | UDP `[transfer] port` (3478)                                                  | STUN, and the TURN relay.                                                                        |

### Signalling

The voice server speaks plain HTTP on `listen_addr`. Put a TLS proxy in front of it at the `url` you
registered:

- pass WebSocket upgrades through,
- set `X-Forwarded-For`,
- list the proxy's address in `[rate_limits] trusted_proxies`.

The server warns at startup when it listens on loopback with no trusted proxies.

### Media

`announced_address` is the address clients send media to: one for IPv4, one for IPv6.

- Behind NAT, set the IPv4 one to the server's public address.
- Set the IPv6 one to the server's stable public IPv6 address. Left out, the server announces the
  address it reaches the internet from, which for IPv6 is often a temporary one.
- Leave both out only when the machine has a public address on an interface.
- **Never set it to a loopback address.**
- A machine without IPv6 needs nothing: the server says `no media over IPv6` in its log and serves
  IPv4. Give `announced_address` only the IPv4 address there.
- Open the media and file transfer ports over both families. See
  [IPv4 and IPv6](../configuration/voice-server.md#ipv4-and-ipv6).

Each media thread receives on one UDP port and one TCP port, from `min_port` up: a server with 8
media threads and `min_port = 40000` takes 40000 to 40007. Opening the whole of `min_port` to
`max_port` leaves room to add threads later. The server logs the ports it took at startup
(`media listening, over UDP and TCP`), and refuses to start when the range holds fewer ports than
`media_threads`. See [Media threads](../configuration/voice-server.md#media-threads).

### File transfers

The transfer port carries STUN, so two people's devices can connect directly, and the TURN relay for
transfers that go through the server. The relay carries no more than `[transfer] relay_mbps` (50) in
all. Set `relay_mbps = 0` not to relay transfers at all.

## Check that it is registered

When a voice server starts, it asks the API servers for the key join tokens are signed with, naming
its id. They answer whether that id is registered.

- If it is not, the voice server logs `this voice server's id is not registered with the deployment`
  with the id, and stops with an error. Fix its `id` and start it again.
- When no API server is up yet, it keeps asking, and the check happens once one answers.

The API servers watch for the same mistake from their side. A voice server whose id is not
registered sends load reports that match no server, so they are dropped, and the server it was meant
to be shows as **Silent** in the dashboard. While such reports keep arriving (from a voice server
already running when it was removed, say):

- each API server logs `a voice server whose id is not registered is reporting` with the id;
- the Server fleet tab lists it under **Voice servers that are not registered**, beside every
  registered server's id to copy.

## When a voice server stops being offered

- A voice server that stops reporting for a minute is no longer offered to people joining calls.
- One that people fail to reach is suspended for `failure_window_seconds` after `failure_threshold`
  of them try in that time, unless it is the last one taking calls.

---

Previous: [Step 5: Serving the web client](5-web-client.md) · Next:
[Step 7: The first administrator](7-first-administrator.md)
