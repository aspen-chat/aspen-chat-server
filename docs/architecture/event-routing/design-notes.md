# Event routing: design notes

The reasons behind the [event routing](index.md) design.

## The feed

### One consumer per server

- **Each API server reads the stream once, with one ordered consumer.** NATS does work in proportion
  to events times API servers, however many people are connected. See
  [Subjects and the feed](subjects-and-feed.md#the-event-feed).
- **The reading watches its consumer with a one-second heartbeat and ends on any doubt.** A cluster
  places the consumer on any of the stream's servers, and one that stops drops the requests waiting
  there without a word, so only the missing heartbeat tells. `async-nats`'s own ordered consumer
  waits out two 15-second heartbeats, or its 30-second request, before making another, so with it a
  lost server would leave every connection without events for up to a minute. Ending the reading
  instead, and opening the next after the last event taken, keeps one way of recovering (the
  dispatcher's) for every failure, and it never loses or repeats an event. A dispatcher held up for
  more than two seconds may end a healthy reading the same way; reopening costs one consumer and
  loses nothing.
- **Routing is split over `event_feed_shards` tasks.** The per-reader cost of fanning an event out
  to a big community is spread across cores.
- **Registration goes through the dispatcher's loop.** Each connection sees each event once, and a
  reconnect storm costs NATS nothing. See [Catch-up](catch-up.md#registering-a-connection).
- **Shards judge catch-ups, not the dispatcher.** The dispatcher only takes the retained events a
  catch-up may pass through. Catch-ups are then judged across the shards rather than one after
  another on the dispatcher.
- **Registering gives its database connection back before waiting for the dispatcher.** Connections
  waiting their turn hold none of the pool.

## Visibility

- **The model is attached to each event as it stood when routed.** A shard judges every reader by
  the permissions of the event's moment, in stream order. See [Visibility](visibility.md).
- **Events that change who may view a channel carry the model before as well.** Those losing view
  learn they have, those gaining it learn they may look the channel up, and nobody else learns the
  channel exists.
- **An unknown channel is viewed by nobody.** A new channel's overrides, published ahead of it,
  reach nobody; they build the model the creation is judged by, so the creation reaches only those
  they let view it. The same overrides are published again after the creation, so that those readers
  hold them too.
- **An unknown permission name is passed over.** A newer server's permission does not cost the whole
  change.

## Publishing

- **`publish_event` resolves the scope on the caller's connection.** An event published inside a
  transaction can name rows that transaction wrote. See [Publishing](publishing.md).
- **`expected_kind` has no wildcard arm.** An entity added without deciding its routing does not
  compile.
- **Events about a user carry one `Aspen-Event-Id` on every copy.** The client drops repeats.
- **`publish_events` sends every copy before awaiting any acknowledgement.** The caller waits one
  round trip for them all, and the stream still keeps the given order.

## Settling

- **Each request runs in a task of its own that finishes even when the client goes away.**
  Abandoning a request between its publishing and its commit rolls nothing back. See
  [Settling and resyncs](settling.md).
- **Events are published before their transaction commits, and a failure announces a resync.** One
  rolled back after publishing leaves events the database does not bear out; the resync tells
  readers to read again.
- **A failure after the publishing transaction committed announces nothing.** What it published is
  true.

## Ending sign-ins

- **`signInsEnded` and `accountBanned` carry `at`.** A new sign-in's first connection, replaying the
  window, is not closed by an end or a ban from before it existed. See
  [Ending sign-ins](sign-in-ends.md).
- **A registration resuming past a retained end is refused.** Its session was checked against the
  database when it identified, possibly before the end committed.

## Catch-up

- **Events from before the user's own changes in the window are judged as they stood then.** The
  database the connection was read from may already show those changes. See
  [Catch-up](catch-up.md#judging-a-catch-up-by-its-moment).
- **Events from before a role change are left out.** Which roles the user held before is not known.
  When that hides what the database's reading would have shown, `replayComplete: false` makes the
  client read its state again rather than miss it.
- **`ready` says what the replay could not vouch for, to every connection.** A first connection's
  replay is judged as a resumed one's is, and a model adopted after a retained change, or a window
  cut short by the byte cap or a server just started, leaves gaps a client cannot otherwise see.
  Rather than every first connection reading its state twice, the frame names the two cases
  (`replayComplete`, `replayedSince`) and the client reads again only in them.
- **A `caughtUp` frame ends the replay.** The client otherwise cannot tell a replay burst from live
  events, and would reconcile a REST read that lands in the middle of one against what the replay
  has yet to write.
- **Profiles are followed by connection, not published per partner.** Appending each DM partner's
  subject where a profile event is published would publish a copy per partner, with no bound. One
  profile subject per user keeps the fan-out at one copy, and each connection follows the bounded
  set of partners it holds.
- **Stream counts are kept in the process.** A server that stops leaves no count behind.

## Reconnect storms

A deployment's people can all lose their connections at once and come back at once: a server
restarts, or an ISP's customers come back from an outage in the middle of the evening. Past a minute
away, each of them reads its whole state again, ten reads at once. See
[Catch-up](catch-up.md#taking-on-streams).

- **New streams are taken on at the pace the server serves them.** A stream is cheap to keep and
  dear to start, since its client reloads right after. Taking every one as it comes would queue
  their reads for the database ahead of the requests of those already connected, until each waited
  out the pool and was refused, and tried again. So a server identifies a bounded number at once,
  and turns new ones away while requests already queue for the pool.
- **A stream turned away is told when to come back, and its client spreads its return.** A fixed
  wait would bring everyone it turned away back together. Each client waits what the server said and
  anywhere up to as long again.
- **Clients spread every retry over a window that grows.** A fixed interval, however long, keeps a
  crowd as synchronized as it arrived, and keeps offering the same load however overloaded the
  server is. A random wait in a doubling window ("full jitter") spreads a crowd out, and spreads it
  further the longer the server cannot take it.
- **A server that stops says so, as Going Away.** Dropped without a close frame, a stream looks to
  its client like a network failing, and its log and its person cannot tell a restart from an
  outage. Closed with 1001 it is a server going away, which the client returns from as it does from
  a drop, spread the same way and on the same session. 1012 (Service Restart) would promise a return
  the server cannot know of: one stopped for good, or to have fewer servers, is not coming back, and
  the client's answer to either is the same. A stopping server waits only a moment for each client's
  answering close, since among a busy server's streams there is always one whose client has gone
  without a word, and waiting `shutdown_seconds` for it would hold every stop that long.
- **A failed reload is tried again by itself.** Left to the person, everyone who saw it fail presses
  Retry, or reloads the page, at about the same moment. Tried again by the client, it is spread out
  like a reconnect and follows `Retry-After`.
- **Address limits count only those who have not signed in.** Many people may share one address, a
  carrier-grade NAT the most of all, and an outage at their ISP brings them all back together.
  Counted by address, they would be held to one share between them, and some locked out for as long
  as the rest stay. Once signed in on a connection or an event stream, it counts toward its user's
  share, which holds an account with many connections as the address did. The address limits then
  bound only what has not said who it is.
- **A signed-in connection whose user has no room stays on its address's share.** Signing in never
  closes a connection, so a request that presents a session is never refused for it.

## Presence

- **Presence is told only to those who watch it.** Every member being told of every member's changes
  costs as the square of a community; a connection names the few hundred users it shows, and only
  changes to those reach it. See [Presence](presence.md#telling-of-changes).
- **A hint names a user, not a status.** Hints from several servers can arrive out of order; the
  router reads each user's presence when it tells, so what it tells is what is true then, and a hint
  that changes nothing tells nobody.
- **Changes are gathered for a second.** A burst (a server restarting, a community's evening) is
  told in a few reads, queries, and frames rather than one each, and a second is too short to
  notice.
- **Who may learn it is decided when telling, not when watching.** A block or a community left takes
  effect at the next telling, which tells the watcher `offline`.
- **Expiries are hinted by in-process timers, kept by every server that sets or reads the key.**
  Valkey's notices of expired keys are lazy and cost every server a subscription to every expiry; a
  timer costs nothing beyond the one entry, and a key renewed elsewhere only makes a hint that
  changes nothing. The server that marks a user online re-arms the timers of all three keys on each
  mark, and a server whose router reads the user for a telling arms them from the keys' time left,
  so a restart loses one server's timers and the next mark or telling rebuilds them.
- **Lost hints are noticed by number and answered by telling everything again.** Core NATS keeps
  nothing, and hints are lost where it cannot help it (a full queue, a publish while it is
  unreachable, a subscriber it drops as slow). Putting hints on JetStream would make each one a
  stored, acknowledged write for something whose value lasts a second, and still leave the queue
  before it. Clients reading everyone whole every couple of minutes would cost every connection's
  whole list on a timer to catch a rare loss, and leave it shown wrong until then. Numbering each
  process's batches, marking one sent after its own drops, and beating when quiet shows every loss
  within seconds to every server it reaches, which reads what it watches from Valkey once: a cost
  paid only on a loss, by the servers that had one. Telling again rather than finding what was lost
  needs no record of what each batch held. See [Losses](presence.md#losses).
- **What one connection cannot watch is read once.** Users past the 500 a connection watches are
  read whole when it connects and told from when a later watch list takes them up, as the reader
  comes to show them.
- **A connection's first watch list is told only of changes; its client reads those users over
  REST.** Telling them as they are would put every reconnecting connection's whole list, hundreds of
  users each, on one router task per server that cannot turn work away. A REST read is a request:
  rate limited, refused with `serverBusy` when the pool is short, and retried by the client spread
  out. It also serves older deployments, which tell nothing. The client reads once the server says
  it took up the list (`presenceWatching`), so a change before the take-up is in the read and one
  after it is told, however far behind the server is; a fixed wait would leave a gap whenever the
  router lagged past it. Users a later list adds are told as they are: few at a time, and cheaper
  decided in the router's batches than in requests.
- **A telling decides at most 50,000 pairs, changes first.** A burst (one user watched by thousands
  here, many connections changing their lists at once) decided in one go would hold the router, and
  a database connection, while hints and watch lists queued behind it. The rest wait for the next
  window.
- **`online` is set only after the chosen status is copied.** The copy in Valkey is what hides an
  invisible user, and Valkey can lose it. Setting `online` first and copying after would show them
  online to anyone reading in between, however briefly, and a crowd coming online at once (after
  Valkey itself restarted, say) makes "briefly" long. Setting it after makes them offline in between
  instead, which is what they chose to show. A mark renews `online` only where it exists, in the
  same one call, so only an arrival ever creates it.
- **Coming online is written in batches, by one task per server.** Each arrival writes a row for
  every membership and copies the override to Valkey. A task of its own for each, in a crowd, would
  make as many tasks queueing for the pool ahead of everyone's requests. Batched, a hundred people
  share a statement, the task holds one connection, and a crowd makes the writes late rather than
  the requests. Rows are locked in key order, since another server may write some of the same
  people's at once.
- **A bot is never away.** It uses Aspen through the API rather than as a person does.
- **A chosen status is kept on the `user` row, with a copy in Valkey.** Statuses are read for whole
  member lists at once; a third key in the same `MGET` costs nothing more, where reading the row
  would add a query to every read. The row is what push and rings decide by, since do not disturb
  holds while the user is offline too, when nothing renews a Valkey key.
- **Do not disturb hides unread marks and counts, not just alerts.** It is for not being drawn back
  in: a badge draws as a chime does. Read positions are untouched, so nothing is lost when it ends.
- **A DM call does not ring someone in do not disturb at all.** A silent ring would still show
  others they are being rung; with none, the call shows in the DM like any other, for them to join
  if they look.
- **Presence answers `offline` to strangers and the blocked.** It does not tell them when a person
  is about.
- **Online counts are made on the server.** No client knows every member of a large community.
- **A sorted set of listed members per community.** Reading every member's keys would cost as much
  as the community is large; the set makes a count cost as much as the number connected.
- **`user:{uuid}:listed` throttles the listing.** The fan-out stays at one write per community per
  half lifetime.
- **Who of a community is online is read once per server and shared.** Every channel and reader of
  the community counts from the same reading, for ten seconds or until a change to a member's
  presence has it read again. A reader's blockers come off and the reader goes on from that same
  reading, so the two corrections never disagree with what was counted.
- **The reader always counts themself.** Someone reading a channel is using Aspen whatever their
  status says, and "0 online" read by one person is false on its face. Away still keeps everyone
  else off the count, since a count of who has Aspen open somewhere would say little about who is
  there.
- **Counts are told by each server's own router, not relayed.** A count differs by reader (the
  reader, their blockers), so one relayed count could not serve every connection. Every server reads
  the presence hints anyway, and counting a community once per window per server where it is viewed
  costs no more than the reads the poll made.
- **Counts follow membership, roles, and overrides too, so no client polls.** A poll of every
  channel shown is a steady stream of reads from every connected client, most of them answering what
  the client already holds; counting again on the rarer events that change who may view a channel
  costs one counting of the community per server that views it.
- **A count is told to a connection at most once each ten seconds.** The owner's limit: a busy
  community's presence changes would otherwise be a frame every couple of seconds to every viewer.
  Changes within the ten seconds wait and the latest is told as they end, so the count is never more
  than ten seconds stale and never stays wrong. A channel begun viewing is told at once, from what
  the server holds of the community, since the client reads no count of its own.
- **What an event moves is counted twice.** The event is published before its transaction commits
  (Event ordering guarantee), so a counting at once may read the database from before it; a second
  ten seconds later reads it after. Counting once, late, would leave the change untold for that long
  even where the commit was quick.
