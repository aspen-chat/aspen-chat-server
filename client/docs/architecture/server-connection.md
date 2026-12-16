# Talking to the server

How the client reaches a deployment: `AspenClient`, the event stream, `AspenSync`, and the
`RecordStore` they fill. The rules are summarised in `client/AGENTS.md`, under Talking to the
server; this page holds them in full.

## Requests: `AspenClient`

Every request goes through `AspenClient` (`packages/protocol/src/http.ts`). It attaches the bearer
token, refreshes the session token before it expires and on a `401`, and replays the request once.
Do not call `fetch` directly for API traffic.

## Second factors, verified addresses, and reverification

A server that requires two-factor sign-in answers every request of an account without a second
factor with `twoFactorEnrollmentRequired`. `AspenClient` notices it on any response and flags the
session (`twoFactorEnrollmentRequired`), and the root layout then shows the enrollment screen
instead of the app until a factor is added and its recovery codes have been dismissed
(`markEnrolled`). A server that requires a verified email address does the same with
`emailVerificationRequired` (and an event stream close of 4428): the session is flagged
(`emailVerificationRequired`) and the root layout shows the verification screen until the address is
verified (`markEmailVerified`). Security changes the server says need a fresh verification go
through `useReauth()` (`src/features/security/reauthContext.ts`), which asks the user to confirm
it's them and tries once more, and resolves to `undefined` when they decline, so an action that has
no result of its own returns one to tell success apart. Sign-in and security (`SecurityPanel`)
changes the password too (`PUT /users/@me/password`, which signs out every other session), for users
of this deployment only. A form that marks a field invalid clears that error as soon as the field is
edited, since an invalid React Aria field blocks the form's next submission.

## Rate limits

Every endpoint is rate limited and may answer `429` `rateLimited` with `Retry-After`. `AspenClient`
retries a read once when the wait is at most `RATE_LIMIT_RETRY_MAX_MS`; a refused write, or a longer
wait, reaches the caller as an `ApiProblemError` whose localized text says to slow down. Code that
polls must stay well inside the server's built-in limits (`server/app/src/rate_limits.toml`), as
presence polling does.

## Problems

Errors are RFC 9457 Problems. Branch on `problem.code`, never on `title` or `detail`, which are
localized prose for display. `unwrap()` converts a failed openapi-fetch result into an
`ApiProblemError` for callers that prefer exceptions.

## The event stream

The event stream (`packages/protocol/src/events.ts`) authenticates with an `identify` first frame,
tracks the sequence of the last event it delivered, and asks the server to resume from it on
reconnect. When it reports `onResyncRequired`, the server could not replay the gap: throw away
cached state and re-bootstrap from REST before applying further events. The `ready` frame also says
what the replay could not vouch for: `replayComplete: false` (the catch-up left out events the
database's reading would have shown) or a `replayedSince` later than the bootstrap began (the
retained window was shorter than a minute) each make `AspenSync` read its state again, and
`catchUpFollows` promises a `caughtUp` frame after the replay, on which the sync goes live, so no
window is read while the replay is still arriving. A server without those fields is treated as one
whose replay was whole. Supply `authenticate` from `AspenClient.freshSessionToken` so a rejected
token is refreshed rather than retried.

Events are routed by the server to the communities the user belongs to and to the user alone,
leaving out channels they may not view, so the client filters nothing itself. An event about a user
reaches the client once per community shared with them; every copy carries the same `eventId` on its
frame and `EventStream` drops all but the first of the last few thousand ids it has seen.

## Trying again

Whatever tries the server again after a failure waits a random time in a window that grows with each
failure (`reconnectDelayMs`), and at least what the server asked, spread over as long again
(`serverDelayMs`): the event stream after a drop, or after an `error` frame with `retryAfterSeconds`
(a server too busy to take it, `serverBusy`), and `AspenSync` after a bootstrap fails for a reason
that passes (no answer, `408`, `429`, `5xx`, honouring `Retry-After`). Never retry at a fixed
interval or at once: when a server restarts, or an ISP's customers come back from an outage, every
client would return at the same moment.

## Sideloads and lists

Reads that accept `include` (community reads, the user's community list, message reads) return
`{ data, included }` whether or not you asked for anything, and `included` holds the same record
types the event stream carries, keyed by type (`channels`, `users`, ...). Pass
`query: { include: ["channels", "members"] }`; the client serializes arrays comma separated because
that is how the OpenAPI document declares them. Prefer one read with `include` over a fan-out of
per-community or per-message requests. Every other list answers `{ data }`, never a bare array, and
every list read past its first page, but for reads of messages placed by message ids and the
dashboard's directories, answers `{ data, nextCursor }`: ask for the next page with `cursor`, and go
by `nextCursor !== null`, never by a page's length (`useCursorPages` in `src/api/useCursorPages.ts`
for a dialog's list, `useCursorLog` for one of the dashboard's, `RecordStore.listCursor` for a list
the store holds). A channel's window of messages, read by `before`, `after`, and `around`, says its
own ends as `moreBefore` and `moreAfter`, which `AspenSync` makes the window's `hasOlder` and
`atLatest`; only for a deployment that sends neither does it go by a page's length
(`moreByPageLength` in `sync.ts`).

## The store

Server state lives in `RecordStore` (`packages/protocol/src/store.ts`), a normalized cache keyed by
record type and id, kept current by `AspenSync` (`sync.ts`): REST bootstrap first, then the event
stream, whose replay window covers the gap. Components read the store through the hooks in
`src/api/hooks.ts`, each subscribed to one store topic; never copy server records into component
state or fetch them with `client.api` directly from a component. New reads and writes go in
`AspenSync`, and new record types go in the store with their event handling.

The store is bounded, as a client left running for weeks must be: what it holds grows with what the
reader's communities are and what is shown, never with how long the session has run. Each collection
that would grow with the session has a bound, past which what was put longest ago goes, but never
what something shows (a subscriber to its topic):

| Bound                    | What                                                                                                                                                                                                                                                                                     |
| ------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `KEPT_WINDOWS_MAX`       | Channels' windows, the 30 shown most recently                                                                                                                                                                                                                                            |
| `LOOSE_MESSAGES_MAX`     | Messages no window holds (arriving in channels not open, a dropped window's, read one at a time), with their reactions, annotations, attachments, and polls                                                                                                                              |
| `UNREAD_TAGS_MAX`        | Unread messages tagging the reader, by id and channel                                                                                                                                                                                                                                    |
| `USERS_KEPT_MAX`         | People, 5,000, never one a held record names (`#namedUsers`: an author, someone tagged or reacting, a sampled member, a DM's people, a caller or ringer, a typist, a ban or mute, an owner, a bot of the reader's), with what is kept of them per community and what plugins say of them |
| `MEMBERS_SAMPLED_MAX`    | A community's member sample with those who joined since it was read                                                                                                                                                                                                                      |
| `THREADS_KEPT_MAX`       | Threads, never one followed, muted, read, open, or started from a message held                                                                                                                                                                                                           |
| `ONE_AT_A_TIME_KEPT_MAX` | Refusals, links' findings, icons, warned messages, one person's ban or mute, removed channels, settled held messages                                                                                                                                                                     |
| `TOUCHES_MAX`            | When each record last changed, for judging reads                                                                                                                                                                                                                                         |

The rest are bounded by what they are of: the reader's communities, channels, roles, settings, and
calls, a page of a list someone reads, or the server's own limits (scheduled messages, pins).
`heldSize` counts every entry held, and a test runs a long synthetic session through every bound and
holds that count flat. So a record may be gone whenever nothing subscribes to it: whatever shows one
by id reads it on demand (`useMessageOnDemand`, `useUser`), and a new collection keyed by message,
channel, or user says what bounds it, and is counted by `heldSize`.

Every `RecordStore` method that changes what a topic shows does so inside `#batch`, which is what
tells listeners; a write outside one changes the store and re-renders nothing.

## Reads that land after events

A REST response never overwrites a record the stream touched while the request was in flight. The
server publishes events before it commits, so a response's snapshot can predate an event the client
already applied, and nothing on the response can say which events it reflects. A write's response
only fills in a record the stream has not delivered yet; updates to existing records are left to
their events entirely. A read's response is installed record by record: `RecordStore` keeps when an
event last changed each record and which messages events removed, every read installer takes the
time its request was sent (`since`) and keeps the held record when the stream touched it at or after
that, and a window read at the latest keeps the messages that arrived while it was in flight. A new
read passes `since` like the rest; a new record type gets a touch time, and a tombstone if events
can remove it. The one place a read installs without `since` is the bootstrap, whose events are held
and applied after it lands.

## Counts

Counts the client keeps up by events are idempotent under replay. Every new connection replays the
stream's last minute over a bootstrap that already reflects it, and a resume replays what was
missed, so a count that adds one per event double-counts unless the event carries the total (poll
results, thread reply counts) or the client can tell a repeat (a message id at or before the read
state's `lastMessage` was already counted). When the server can send the total, ask for it rather
than counting.

## Updates

Update events and update requests are JSON Merge Patches: an absent field is unchanged, `null`
clears a nullable field. Apply them field by field; never replace a cached record wholesale with an
update payload.

## Order and time

Ids are ordered with `compareIds` and instants with `compareInstants`
(`packages/protocol/src/order.ts`), never `localeCompare`, whose order depends on the reader's
language. Names are compared the way the server compares the same names, never by a collator. One
place does not yet: the store breaks a tie of `sortIndex` between channels or between categories
with `localeCompare` (`compareBySortIndex`), where the server's reads order them by name by code
point and then by id ([The REST API](../../../docs/architecture/rest-api.md#orders-people-chose)). A
bot command's name is the same as another when their `toLowerCase` forms are (`sameName`), as the
server's Rust `to_lowercase` folds them (`app::bot_command`); both apply Unicode's default case
mapping, whatever the reader's language. Names the database keeps unique by PostgreSQL's `lower`
(custom emoji in a community, usernames) are the database's to fold, and its folding may keep apart
two that `toLowerCase` folds together, so the client folds one only to look it up, and only where
exactly one candidate fits once the name as written has found none (`encodeCustomEmoji`).

A time the server stamped (an expiry, a ring's `until`, a poll's close) is judged on that
deployment's clock: `AspenClient.clock` (`ServerClock`, `packages/protocol/src/serverClock.ts`),
whose offset `AspenSync` takes from each `ready` frame's `serverTime`, zero for a server without it.
The offset is saved on the device for each deployment (`ClockOffsetStore`), and a run starts from
the saved one until its first `ready`; `ServerClock.heard` is true only once a `ready` of this run
has been taken, which is what anything that cannot be undone waits for. Never compare one with
`Date.now()`. What the device stamped itself, on receipt, it judges with its own clock.
[Deployments](deployments.md) lists each judgement.

## Failed reads

A read that fails is not a read that found nothing. Only the answer that means it (a Problem's
`notFound`, through `refusedWith`; a `404` from an endpoint an older deployment may lack) is taken
as absent. Any other failure is surfaced or tried again, never installed as an empty list.
