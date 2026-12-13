# Configuration design notes

The reasons behind the settings described in
[Configuration](../../operators/configuration/index.md). For engineers changing
`server/app/src/aspen_config.rs` or `voice_server/src/config.rs`.

## File and database

- **What a server needs to start, or what is bound to the deployment's machines and domain, is in
  `aspen.toml`; a policy administrators choose is in the database.** Every server then follows one
  answer, and a change takes effect at once without a restart.
  ([Deployment settings](../../operators/configuration/deployment-settings.md))

## Services

- **The pool refuses work after `database_pool_wait_seconds` rather than holding it.** A pool that
  runs dry (NATS slow to acknowledge, or more work than connections) would otherwise hold work until
  a connection frees. ([Services](../../operators/configuration/services.md))

## Connections

- **The listener limits connections per address, per network, and in total, with handshake and
  header timeouts.** Clients that open connections and then send nothing, or send a byte at a time,
  cannot then hold every socket the server has.
  ([Connections](../../operators/configuration/connections.md))
- **`max_per_network` sits alongside `max_per_ip`.** Whoever holds many addresses in one block
  cannot take the server's connections by spreading over them.
- **A connection someone has signed in on counts toward `max_per_user` instead.** Behind a
  carrier-grade NAT thousands of people share an address; counted by address they would be held to
  one share between them, and an outage at their ISP brings them all back at once. The address
  limits then bound what has not said who it is, and the user's share what has.
- **`max_identifying_event_streams` defaults to half the database pool.** Identifying a stream reads
  the database, and its client then reloads; holding identifies to half the pool keeps the rest for
  requests while a crowd connects.
  ([Event routing](../event-routing/design-notes.md#reconnect-storms))
- **`ipv6_prefix` defaults to 64.** One household holds a whole /64.
  ([Rate limits](../../operators/configuration/rate-limits.md))

## Accounts

- **`max_communities_per_user` exists to bound work.** It bounds how much each connection reads and
  how far one profile change spreads within its request. Bots are exempt: a profile change of a bot
  reaches its communities through a job in batches.
  ([Accounts](../../operators/configuration/accounts.md))

## Media

- **Files outside the inline types are stored as `application/octet-stream` with
  `Content-Disposition: attachment`.** A browser then saves them rather than running what they hold
  at the deployment's media address. ([Media](../../operators/configuration/media.md))
- **Uploads go under `uploads/` and are copied into place on confirmation.** An upload URL used
  again later then changes nothing anyone reads.
- **Link previews fetch only public addresses on ports 80 and 443.** A link cannot make the server
  reach its own NATS, PostgreSQL, or metrics at its public address.

## Previews

- **Previews are made as jobs, by any server with `make` and `[jobs] run` on.** A server that dies
  leaves its work to the others. ([Jobs](../jobs/index.md))
  ([Previews](../../operators/configuration/previews.md))
- **`ffmpeg` and `ffprobe` are confined, and operators are told to isolate the server too.** A
  decoder is a large body of C reading files anyone can send, so a flaw in `ffmpeg` should reach as
  little as possible.
- **The SVG renderer and its fonts are on by default, and shipped with the images and Ultra Lite.**
  Unlike `ffmpeg`, they are Aspen's own, built from the repository, so every deployment can draw
  SVGs; a server without them only loses SVGs' previews, and says why. `svg_fonts` defaults to where
  the image puts them (`/usr/share/aspen/svg-fonts`).
  ([Previews](../../operators/configuration/previews.md#the-svg-renderer-and-its-fonts))

## Voice

- **`session_silence_seconds` is fifteen minutes.** Long enough that a brief network fault ends no
  call, and short enough that the calls of a dead voice server nobody tries to join do not stay on
  record for hours; one someone tries to join is ended at once.
  ([Voice calls](../../operators/configuration/voice.md))
- **`idle_session_seconds` ends calls that never had two people.** A forgotten client cannot hold a
  place on a voice server.
- **A voice server's `url` must be `https` wherever `public_url` is.** Browsers on an `https` page
  refuse unencrypted WebSockets.
- **Each media thread takes one UDP and one TCP port, and every connection on it shares them.** The
  thread tells a datagram's connection by the address it came from, or for a first ICE check by the
  username it names, so the ports a server takes follow the number of threads rather than the number
  of people, and no range need be sized to its capacity. TCP is there for networks that block UDP.
  ([Voice server](../../operators/configuration/voice-server.md#media-threads))
- **`min_port` and `max_port` are a range, though each thread takes one port.** The range is what an
  operator opens, so threads can be added without touching the firewall, and the server refuses to
  start when the range has too few ports rather than taking ports nobody opened.
- **A connection that has not connected within thirty seconds ends, and takes its person out of the
  call.** Someone whose media cannot arrive is not shown in a call they cannot hear, and their
  client joins again. ([Voice server](../../operators/configuration/voice-server.md))
- **Each media thread's UDP socket asks for 4 MiB buffers.** Every connection on the thread shares
  the socket, so a burst of joins (a thousand DTLS handshakes at once) must fit in it; the kernel's
  default of about 208 KiB drops handshakes at that load.

## Plugins

- **`concurrency_per_plugin` caps one plugin below the total.** One busy plugin leaves room for the
  rest. ([Plugin limits](../../operators/configuration/plugins.md))

## Jobs

- **Jobs wait in the database.** None is lost to a restart, every server that runs jobs takes its
  share, and one that stops part way through a job leaves it to another within a minute.
  ([Jobs](../../operators/configuration/jobs.md), [how jobs work](../jobs/index.md))
- **Each class of job keeps one place of its own within `concurrency`.** A busy class never holds up
  the others.

## Search

- **`deep_concurrency` is one number for the deployment, not per server.** What a long search uses
  is the database, which the servers share. ([Search](../../operators/configuration/search.md),
  [how search reads](../search.md))
- **It defaults to two.** No API server can see how many cores the database server has, and two is
  safe on the smallest machine a deployment runs on.
- **`round_seconds` is a setting.** The right value depends on the timeouts of whatever stands
  between the apps and the server, which only the operator knows.

## Email

- **An `smtp://` URL with credentials needs `?tls=required` unless the host is local.**
  `tls=opportunistic` can be stripped by whoever sits between.
  ([Sending mail](../../operators/configuration/email.md))

## Metrics

- **The metrics listener stays off public interfaces.** The figures describe the deployment's
  inside. ([Metrics](../../operators/configuration/metrics.md))

## Rate limits

- **`fail_closed` endpoints are refused while Valkey is down.** An outage then does not allow
  unlimited guessing of passwords, codes, and invites.
  ([Rate limits](../../operators/configuration/rate-limits.md))
- **`username` counts attempts per network.** Guesses from one network cannot lock the name's owner
  out from anywhere else.
- **`username_failures` counts wrong passwords from every network together.** Guessing from many
  networks at once is held too.
- **A dimension the server does not know is ignored with a warning, not refused.** Dimensions come
  and go between versions, and an `aspen.toml` that names one this version lacks should not keep it
  from starting after an upgrade or a rollback. An endpoint or path parameter that does not exist
  still stops it: those are typos, not another version's settings.

## Federation

- **`max_arrivals_per_home_per_day` caps first arrivals from one deployment.** A deployment that
  makes accounts in bulk cannot fill this one with them.
  ([Federation settings](../../operators/configuration/federation.md))
- **Calls to private and loopback addresses are refused unless `allow_private_addresses`.** Naming a
  deployment cannot make the server reach inside its own network.

## Deployment settings

- **`large-community-members` takes Mention everyone from the everyone role past a size, and makes
  the community's channels notify of tags.** One `@everyone` cannot reach that many people by
  accident, and nobody is told of every message of a community that large unless they ask to be.
  ([Deployment settings](../../operators/configuration/deployment-settings.md))
