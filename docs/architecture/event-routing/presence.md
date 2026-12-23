# Presence

Presence is kept in Valkey (`app::user_status`). Clients read it for the users they show, and an
event stream connection that watches users is told of changes to them as they happen, gathered for
up to a second (`app::presence_feed`; see [Telling of changes](#telling-of-changes)).

## States

| State          | When                                                                                         |
| -------------- | -------------------------------------------------------------------------------------------- |
| `online`       | They have a connection and have used Aspen recently.                                         |
| `away`         | Connected but idle, or connected and they chose away.                                        |
| `doNotDisturb` | Connected, and they chose do not disturb.                                                    |
| `invisible`    | Connected, and they chose invisible. Told only to themself; everyone else is told `offline`. |
| `offline`      | No connection is left.                                                                       |

A chosen status holds only while they are connected: offline is offline whatever they chose.

## Valkey keys

| Key                  | Set by                                                                                                                                                                                                           | Lifetime                                      |
| -------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------- |
| `user:{uuid}:online` | Connecting the event stream, or any authenticated request. Refreshed by the stream's pings. Each server marks one user at most every fifteen seconds (`user_status::MARK_EVERY`, a quarter of the key's minute). | Refreshed while connected                     |
| `user:{uuid}:active` | Each `activity` frame a client sends on its event stream while its user interacts with it. At most once a minute; the stream ignores closer ones.                                                                | `[presence] away_after_seconds` (ten minutes) |

- Finding `online` not set is the user coming online. Their arrival writes `user.last_seen_at`,
  copies their override (below), and only then sets `online`, so until it is done they show as
  offline to everyone. It writes `community_user.last_seen_at` on each of their memberships too,
  which orders the member sample, unless they arrive invisible. A mark that finds the key set renews
  it (`SET … XX`), and one that finds it not set leaves it to the arrival.
- What follows from either key being set is done in batches by one task per server
  (`app::presence_upkeep`), at most 100 people to a statement, on one database connection at a time:
  coming online's writes and override copy (below), and listing them in their communities. A person
  waits there at most once, so what waits is bounded by those this server marked online. Rows are
  locked in key order, since another server may write some of the same people's at once.
- Both keys belong to the user rather than a connection. Any active device keeps them online, and
  any connected one keeps them from going offline.
- A bot is never away. Whatever marks it connected sets its `active` key too, for as long.

## Choosing a status

A user may show invisible, away, or do not disturb in place of what their connections say, for a
while or until they change it (`app::presence_override`).

| Part        | Where                                                                                                                                     |
| ----------- | ----------------------------------------------------------------------------------------------------------------------------------------- |
| Logic       | `app::presence_override`                                                                                                                  |
| Columns     | `user.presence_override` (`invisible`, `away`, or `doNotDisturb`) and `presence_override_until` (`NULL` for one that lasts until changed) |
| Valkey copy | `user:{uuid}:override`, expiring at `presence_override_until`                                                                             |
| Event       | Custom `presenceOverrideChanged`, on the user's own subject                                                                               |

| Endpoint                              | Does                                                                                                                                                                      |
| ------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `GET /users/@me/presence-override`    | The override in force, or `null` fields for none                                                                                                                          |
| `PUT /users/@me/presence-override`    | Sets one. `durationSeconds` is absent or `null` for until changed, at most thirty days (`MAX_OVERRIDE_SECONDS`). `201` when none was in force, `200` when it replaced one |
| `DELETE /users/@me/presence-override` | Ends it                                                                                                                                                                   |

- An override that runs out ends on each device, with no event, judged there by the server's clock
  (`serverTime` on `ready`). Valkey lets its copy go at the same moment, and the row's `until` has
  passed, so neither is read back.
- The copy is written while the transaction that changes the row holds it locked, so concurrent
  changes reach Valkey in the order they commit. A transaction that fails after writing it puts back
  what is committed.
- Coming online copies the row again (the same statement that writes `last_seen_at` reads it back),
  so a Valkey that lost the copy has it again, and sets `online` only after the copy. Both are
  written while the arrival's transaction holds the row, so an override set meanwhile reaches Valkey
  after them rather than being undone by them. Wherever `online` exists the copy does too, so
  someone who chose invisible is never shown online, even right after Valkey lost its keys. An
  arrival that cannot read the row, or write the copy, leaves `online` unset: the user shows
  offline, and the next mark, at most fifteen seconds later while they stay connected, tries again.
- Deleting an account clears both.
- Clients set it on every deployment they use alike, since it is the person's, not one deployment's.

### What do not disturb does

Connected or not:

- No phone is woken for them, by a message or a plugin's notice (see [Push](../push.md)), and the
  `read` pushes sent them meanwhile carry a badge of 0.
- No DM call rings them (see [Calls in DMs](../threads-and-dms/dm-calls.md)).
- Their clients tell of nothing and show no unread marks or tag counts. What arrives is still unread
  once it ends.

### Who learns of it

- What they chose, and until when, reaches only them: the endpoints are `@me`'s, and the event their
  own subject's.
- Others learn only the status it makes, by the same rules as any presence (below): invisible is
  `offline` to them, and is neither counted online nor sorted among the connected in a member
  sample.
- An override changes nobody's access, so nothing open needs to be rechecked when it is set or ends.

## Reading presence

- Clients ask `GET /users/statuses?ids=…` (at most 100 ids) for the users they show.
- The GPUI client does so once a connection, once the server says it has taken up whom the
  connection watches (`presenceWatching`), and again only after `PRESENCE_RETRY` (thirty seconds)
  when that read failed; its event stream tells it of every change after, even past a hint lost
  between servers (see [Losses](#losses)). The TypeScript client reads them again every two minutes
  besides.
- Every record that carries `onlineStatus` fills it the same way for the caller:
  `GET /users/{user}`, the `users` sideloaded with messages, reactors, DMs, blocks, and report
  cases, members, and bots.

## Telling of changes

| Part     | Where                                                                                                                           |
| -------- | ------------------------------------------------------------------------------------------------------------------------------- |
| Logic    | `app::presence_feed`                                                                                                            |
| Hints    | Core NATS subject `aspen.presence` (`PRESENCE_SUBJECT`), a JSON array of user ids, numbered in its headers                      |
| Watching | The client frame `watchPresence`, at most `MAX_WATCHED_PRESENCE` (500) users                                                    |
| Telling  | `ephemeral` frames of type `presence`, each a list of `{id, onlineStatus}`, and `presenceWatching` for each watch list taken up |
| Window   | `PRESENCE_WINDOW_MILLIS` (one second)                                                                                           |

### Hints

A hint says only that someone's presence may have changed. It is made:

| By                                 | When                                                                |
| ---------------------------------- | ------------------------------------------------------------------- |
| `user_status::mark_user_online_id` | Their `online` key was not set: they came online                    |
| `user_status::mark_active`         | Their `active` key was not set: they were away and used Aspen again |
| `presence_override`                | They chose a status or ended one, once it is committed              |
| `block`                            | They blocked someone or lifted a block, once it is committed        |
| A timer at each expiry             | Their `online` key, `active` key, or timed override ran out         |

- The timers (`PresenceFeed::expires`) are one per user and kind on each server, the latest
  replacing the last, a second after the expiry. They are set:
  - by the server that sets what runs out: a key, or an override's copy;
  - by every mark of a user's `online` key (`user_status::mark_user_online_id`, at most every
    fifteen seconds per server while they are connected), which reads how long their `active` and
    override keys have left in the same round trip and sets this server's timers for all three;
  - by every server whose router reads the user's presence for a telling
    (`user_status::raw_statuses_with_expiries`), from how long each key has left then, so the timers
    live wherever the user is watched.
- A server that restarts loses its own timers alone. The next mark of the user's `online` key, from
  any of their devices, and the next telling of them on any server set them again. A key renewed by
  another server meanwhile makes a hint that changes nothing, and the telling it causes sets the
  timer again from the renewed key.
- One task per server gathers the hints made meanwhile into one message, at most 4096 users.
- A user's coming online is hinted once their override is copied and their `online` key set
  (`app::presence_upkeep`).

### Watching and telling

1. A connection names the users it shows with `watchPresence`. Each replaces the last, in a slot of
   the connection's own that the router empties (`RouterHandle::lists`), so no connection's lists
   crowd out another's; the router takes up at most one per window.
2. One router per API server keeps who watches whom. It reads every hint and keeps those for users
   watched here.
3. From the first hint or watch list kept, it waits one window, then, in a task of its own while the
   router goes on taking hints, lists, and connections (one telling at a time):
   1. reads the presence of every user to tell of in batched `MGET`s (`user_status::raw_statuses`);
   2. decides in one query per 5000 pairs which watchers may learn each
      (`user_status::presence_visible_pairs`, the same rule as below), but for pairs it decided in
      the last ten seconds (`DECIDED_FOR`) and has heard no hint for the user since
      (`presence_feed::Decisions`, at most 200,000 kept);
   3. sends each connection one frame holding only what differs from what it was last told of each.
4. A user that a connection's watch list adds is told to it whatever they are, except the users of
   its first list, which its client reads whole over REST once the list is taken up (see
   [Design notes](design-notes.md#presence)). From the take-up on, every change is told.
5. A connection's lists after its first add at most 500 users at once (`ADDED_BURST`) and 1,000 a
   minute (`ADDED_PER_MINUTE`), in the order the list names them. The rest of a list wait, taken up
   a telling at a time as the budget allows, unless a newer list replaces it.
6. Each list taken up whole is answered with a `presenceWatching` frame, at the telling that takes
   it up, or the next one when the connection's queue is full. A list replaced before it was taken
   up is never answered.
7. Someone a watcher may no longer learn the presence of is told to them as `offline`.

### Losses

Core NATS keeps nothing, so a hint can be lost: dropped from a full queue on the server that made
it, published while that server could not reach NATS, or missed by a subscriber NATS dropped as slow
or that was reconnecting. Each loss is noticed, and answered by telling everything again.

| Header                    | What it holds                                                                        |
| ------------------------- | ------------------------------------------------------------------------------------ |
| `Aspen-Presence-Origin`   | The publishing process, a random id chosen as it starts (`ORIGIN_HEADER`)            |
| `Aspen-Presence-Sequence` | The batch's number among its origin's, from one (`SEQUENCE_HEADER`)                  |
| `Aspen-Presence-Lost`     | Present when its origin dropped or failed to publish hints before it (`LOST_HEADER`) |

- **Publishing.** The task that gathers hints numbers each batch it publishes. It marks the next
  batch lost when a hint or an expiry could not be queued (`PresenceFeed::changed`,
  `PresenceFeed::expires`, a full timer list) or a publish failed. Every `HEARTBEAT` (five seconds)
  in which it published nothing it publishes an empty batch, so a batch lost after the last of a
  burst shows within seconds.
- **Hearing.** Each of the server's two routers reads hints through a `HintFeed`, which keeps the
  last number heard from each origin, forgetting one silent for `ORIGIN_FORGOTTEN_AFTER` (a minute).
  A batch is a loss when:
  - its number is not one more than its origin's last;
  - it is marked lost;
  - its origin is heard first, past its first batch, `FIRST_HEARD_AFTER` (fifteen seconds) into the
    subscription, since an origin publishes at least every two heartbeats, so the batch before was
    published while this server listened (this covers an origin heard again after it was forgotten);
  - its payload cannot be read.

  The feed is a loss too when its subscription ends (it subscribes again) or the server is back
  after being cut off from NATS (`Bus::connected`, looked at every heartbeat), and it numbers what
  it hears afresh after either. A batch with no numbers, from a server that does not number them,
  shows nothing.

- **Telling again.** On a loss the presence router marks every pair it watches to be told
  (`Router::hints_lost`) and forgets its kept decisions, so the next tellings read everyone watched
  here from Valkey, as many pairs a window as `MAX_PAIRS_PER_TELLING` allows, and send each
  connection only what differs from what it was last told. The online count router makes every
  community and DM viewed here due once (see
  [Online count of a channel](#online-count-of-a-channel)).

A loss costs each server that noticed it one telling of everything it watches. A server that loses
hints, and those that miss them, are told in the log (`warn`). `lost_presence_hints` in
`scripts/check_permissions.py` changes a watched user's presence in Valkey alone, then publishes a
batch whose number skips one, and one marked lost, and checks that each has the change told.

### Cost

- Nothing is done for a change no connection here watches but reading its hint.
- A telling costs one batched read (an `MGET` of every user's three keys and a `PTTL` for each, in
  one pipeline) and one query per 5,000 pairs, per window per server.
- One telling decides at most `MAX_PAIRS_PER_TELLING` (50,000) connection and user pairs, so at most
  ten queries, changes first; the rest wait for the next window.
- A client changing its lists fast gets no more users decided than its budget, and lists it named in
  the last ten seconds are decided from what the router kept.
- Memory is one entry per connection per user watched, at most 500 per connection, one timer per
  user and kind marked or read for a telling on this server (an override's lasts until it runs out,
  up to thirty days, whether or not the user is still watched here), and the kept decisions.

## Who may see it

Someone's presence is told only (`app::user_status::presence_visible`, through `statuses_for`):

- to themself;
- to those who share a community or a DM with them;
- to those who own them as a bot;
- never to anyone they have blocked.

To everyone else it answers `offline`. The member sample leaves out those who blocked the caller
(see [Members](../roles-and-permissions/members.md)).

## Online count of a channel

`GET /channels/{channel}/presence` (`app::channel_presence`) counts how many people are online in a
channel, and `channelOnline` frames tell a connection viewing it the count, at once and as it
changes, at most once each ten seconds. It counts those whose status is online or do not disturb,
not away or invisible:

- among the community's members who may view the channel (`app::visibility::viewers`); or
- among a DM's recipients;
- and always the reader, whatever their own status: they are using Aspen to read it. Others count
  them as their status says.

A thread counts as its parent.

### The listing set

Each community has a Valkey sorted set, `community:{uuid}:online`, of members who may be online.
Each is scored with the Unix time their listing runs out.

- Setting either of someone's presence keys lists them in each of their communities, for the longer
  of the two keys' lifetimes and half as long again.
- `user:{uuid}:listed`, living that half, keeps the fan-out to one write per community per half
  lifetime, however often they are active or connected.
- Joining a community lists the joiner there at once.
- So the set holds everyone connected, away or not.

### Counting

1. Read the listings that have not run out, dropping those that have.
2. Confirm each by its presence keys.
3. Keep those who may view the channel.

It costs as much as the number connected.

- Each server keeps who of a community is online, by the roles they hold, for all its channels and
  readers (`CommunityOnline`, in an `app::recent` `Recent`): for ten seconds, or until the router
  below reads it again. Requests that arrive while one is being worked out wait for it rather than
  starting their own.
- The reader is added to what is kept, less themself when it holds them, so their own status never
  takes them off their count.
- Nobody is counted for someone who may not learn their presence (`presence_visible`):
  - a DM's count keeps only those the caller may;
  - a community channel's count has the caller's blockers who are online and may view it taken off,
    from the same reading.

### Telling of changes

| Part    | Where                                                                                                                                                                                                   |
| ------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Logic   | `app::channel_presence::live`                                                                                                                                                                           |
| Viewing | The client frame `viewing`, at most `event_feed::MAX_VIEWING` (8) channels                                                                                                                              |
| Telling | `ephemeral` frames of type `channelOnline`, `{channelId, online}`                                                                                                                                       |
| Moves   | The presence hints of `aspen.presence` (above), and the event feed's changes to who may view what or belongs where (`OnlineFeed::moved`), read by a router per server                                   |
| Windows | `WINDOW` (two seconds) between looks for the communities of hinted users; `TOLD_EVERY` (ten seconds) between two counts of a channel told to one connection, and between two countings of one community |

1. Each connection's `viewing` list is looked up by a task of its own: `channel_access`, then where
   each channel is counted from (a community and its governing channel, or a DM and its recipients).
   A channel it may not view is left out. A channel looked up is not looked up again for five
   seconds (`LOOKED_UP_FOR`).
2. One router per API server keeps which connections view which communities' channels and which DMs.
3. A channel a connection begins to view is counted for it at once, and told at once, so the client
   reads no count over REST. It is counted from who of its community this server last read online
   (`CommunityOnline`, as a REST read counts it) only when that reading was begun while the
   community was followed (below), and was not due; otherwise from a reading made then.
4. What moves a count makes its community, or the DM, due:
   - a presence hint: every window with hints, the router finds in one query per 5,000 hinted users
     which communities viewed here they belong to (`community_user (community, "user")`), and a DM
     is due when a hinted user is a recipient. More than 65,536 hinted users between windows
     (`MAX_HINTED`) make every community viewed here due;
   - hints lost (see [Losses](#losses)): every community and DM viewed here, once;
   - the event feed (`app::event_feed`), as it follows the stream, for each change to who may view
     what in a community (a role's permissions or its deletion, an override, a channel moved or
     deleted, a category deleted, the owner, a resync), each membership made or ended and each
     member's roles changed (on the member's own subject), and each DM whose people changed (whose
     new people it follows from then). Such an event is published before its transaction commits, so
     the community or DM is counted as soon as it may be and again one `TOLD_EVERY` later, by when
     the change is in the database. A full queue (4,096) makes everything viewed here due.
5. It counts at most 500 due communities a tick (`COMMUNITIES_PER_WINDOW`), four at once, the rest
   later, and none counted in the last `TOLD_EVERY`, which waits for it to pass. For each it reads
   who is online again (the `CommunityOnline` REST reads then reuse), checks in one query that each
   reader may still view the channel (`visibility::may_view`), and reads their blockers among those
   online in one more. A connection's DMs are counted at most once a `TOLD_EVERY` too, from their
   recipients read again, so a reader who left is told nothing.
6. Each connection is told a channel's count when it differs from what it was last told, at most
   once each `TOLD_EVERY`. A count that changes within it waits, the latest replacing the last, and
   is told as it ends, unless it came back to what was told. One that finds the connection's queue
   (four frames) full waits for the next tick, a second later.

#### Which kept reading a count may use

A server follows a community's presence hints only while a connection there views one of its
channels: from when the first begins to (`Followed::since`) until the last stops. Hints of a
community nobody views are dropped. So a kept `CommunityOnline` is reused for a live count only
while the server has followed the community since the reading was begun: every change since then was
hinted, and a hinted change is counted anew for every viewer. A reading begun before, by a REST read
or for a viewer since gone, may hold someone online whose presence has since run out, and whose hint
was dropped; with nothing hinted later, a count from it would stay wrong for as long as the channel
is viewed. `Recent::get_or_work_since` reuses only a reading begun at or after the time it is given,
and the router gives the time the community was followed from. Moving between channels of one
community leaves it followed throughout.

A REST read (`GET /channels/{channel}/presence`) reuses whatever reading is kept, however it was
made: it is a single answer, not one kept up to date, and is at most ten seconds (`FRESH_FOR`) older
than the read.

#### Cost

- A community is read at most once a `TOLD_EVERY` on each server where a connection views one of its
  channels and something moved its count: the reading REST counts make anyway, one query for who may
  view, and one for blocks. A channel newly viewed costs those two queries for its viewer alone,
  from what is held of the community when the reading is new enough, and the reading as well when it
  is not: when this server only now follows the community, or a change waits to be counted there.
- Finding the communities is one query per window per server for every 5,000 hinted users.
- Memory is one entry per connection per channel viewed (at most eight) with the count it waits to
  tell, the hinted users held between windows (at most 65,536), and when each community viewed here
  was last counted.

### The member sample

The member sample (see [Roles and permissions](../roles-and-permissions/index.md)) reads the same
set. It keeps those whose keys say they are online, away, or in do not disturb, but not the
invisible. Each server keeps a community's for ten seconds the same way.

## When access is given or taken away

1. **Who can observe it, and by which routes?** Those who may learn it (above), by REST
   (`GET /users/statuses`, and every record carrying `onlineStatus`) and by `presence` frames on an
   event stream that watches them. Counts of it, by `GET /channels/{channel}/presence` and
   `channelOnline` frames, to those who may view the channel. It is never pushed to a phone,
   searched, or carried by a stored event.
2. **What decides it, and where is that checked?** `presence_visible`, for REST reads in
   `statuses_for`, and for frames by `presence_visible_pairs` at each telling, never when a
   connection names whom it watches. A count is told only to a reader `channel_access` let view the
   channel when the connection named it, and whom `visibility::may_view` (or a DM's recipients, read
   again) still lets at each counting.
3. **When the deciding permission is lost, what happens to what is already open?** A block hints the
   blocker, so the blocked watcher is told `offline` within a window, and no decision kept from
   before the hint is used. Leaving a community, a removal, a ban, or a DM ending takes effect at
   the next change to that person, which the watcher is told as `offline` (a user the watcher names
   again within ten seconds may be told by a decision kept from before); meanwhile the watcher's
   client drops the member with the community's events, and so stops watching them. A reader who may
   no longer view a channel is told no more of its count from the next counting, whatever their
   client still names in `viewing`, and a REST read is refused; the change that took it, a role's,
   an override's, or the membership's end, makes that counting due at once (`OnlineFeed::moved`),
   and those who still view the channel are told the count without them. A sign-out, a password
   change, a ban from the deployment, or an account deleted closes the watcher's streams, which ends
   their watches.
4. **When it is gained, how does a client already open find out without a reload?** It watches whom
   it now shows, and is told each of them at the next telling, as a user its watch list adds is; on
   a new connection, it reads them whole. A count is told at once for a channel a connection begins
   to view, and a change that lets more view a channel (a role, an override, a member joining) makes
   its community due, so those already viewing it are told the count with them.
5. **Does every path that changes it announce it?** Every change to a key or override hints, at once
   or by a timer at its expiry, kept on the server that set it and on every server that watches the
   user, so no one server's restart loses it, and a hint lost on its way is noticed and everything
   watched is told again (see [Losses](#losses)). A change to who may learn it hints only for a
   block; the rest are caught at the next change. Every change to who counts in a channel is an
   event of the stream, which each server's event feed reads whole and hands the router
   (`moves_online_counts` decides each by name).
6. **Is it published inside the transaction that makes the change?** Hints from overrides and blocks
   are made once the transaction commits; the rest change Valkey, which has no transaction. A hint
   is published on core NATS, which keeps nothing, so its loss is noticed by number and answered by
   telling again (see [Losses](#losses)).

[Design notes](design-notes.md#presence)
