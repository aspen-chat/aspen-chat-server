# Standing, deletion, and bans

A foreign user stays welcome only while their home says so (phase five). This page covers the
standing check, the notices a home sends when an account is deleted or refused, and banning foreign
users.

## Where it lives

| Part                       | Code                                                                                                                              |
| -------------------------- | --------------------------------------------------------------------------------------------------------------------------------- |
| Standing check             | `app::federation::standing` (`MAX_USERS`, `MAX_DUE_PER_PASS`, `CONFIRM_BUDGET`, `shut_out`, `shut_out_step`, `refresh_documents`) |
| Who is due                 | `user_home_confirmed`, `standing::due_users`, `standing::hand_on`                                                                 |
| What a home answers        | `standing::standings_at`                                                                                                          |
| Notices of refusal         | `notices::queue_refused`, `notices::queue_left`, `notices::tell_refused_step`, `user_foreign_deployment.refused_at`               |
| Ending sessions            | `app::login::revoke_all_sessions`                                                                                                 |
| Statement size             | `jws::MAX_LENGTH`                                                                                                                 |
| Which senders are accepted | `received::Senders::AdmittedOrPinned`                                                                                             |
| Bans                       | `app::user_ban`                                                                                                                   |

## Settings

| Setting                                  | Default | Meaning                                                |
| ---------------------------------------- | ------- | ------------------------------------------------------ |
| `[federation] standing_interval_seconds` | An hour | How often foreign users are confirmed with their homes |
| `[federation] standing_grace_seconds`    | A day   | How long an unreached home is tolerated                |

## The standing pass

About every `standing_interval_seconds`, checked at least every five minutes, one API server runs a
pass: the one that claims the recurring job `confirmStanding` (see [Jobs](../jobs/index.md)).

1. It picks the homes with users due, at most `MAX_HOMES_PER_PASS` (192), the home whose user has
   been due longest first, stepping from one home to the next through `user_home_confirmed`.
2. It picks the users with a session here who are due of each, at most `MAX_DUE_PER_PASS` (5000) a
   pass, shared evenly among those homes. Of each home, those never answered for come first, then
   those answered for longest ago (`user.home_confirmed_at`).
3. What a home leaves of its share, having fewer users due, is handed on evenly to the homes that
   filled theirs, which are read again with the larger share (`hand_on`), up to four reads in all
   (`SHARE_ROUNDS`).
4. What the pass still has room for asks, in the same way, about foreign users with no session here,
   of the homes it would ask at all (neither suspended nor shut out by both immigration gates). They
   can do nothing here until their home signs them in again, so they come last; asking about them
   catches a deleted or refused account whose notice (below) never arrived. A pass stays within
   `MAX_DUE_PER_PASS` however many have ever visited.
5. It asks their homes about them, sixteen homes at a time, each chunk of a home's users within
   twenty seconds of its own, and each home within a minute in all (`HOME_BUDGET`).
6. Chunks not asked within the home's minute or the pass's four minutes (`CONFIRM_BUDGET`) are left
   due for the next pass rather than counted against their home.
7. It holds no pooled connection while it waits on a home.
8. Each request is a signed `aspen-standing-request+jwt` POSTed to the home's
   `/api/v1/federation/standing`.
9. The home answers with a signed `aspen-standing+jwt`.
10. The pass applies each answer (below). Those in good standing, and those refused who have no
    session here, are recorded as answered for together, in one database update.

The same pass refreshes other deployments' documents and prunes unused ones; see
[The directory](directory.md#refreshing-documents).

### Limits

- Each request names at most `MAX_USERS` (128) users, so that it and its answer fit within the 24
  KiB a statement may be (`jws::MAX_LENGTH`).
- An answer's body is read no further than that.
- A home that keeps failing is left alone for a while, the wait doubling up to an interval. Its
  users still lose their sessions at the grace.

## Answers

| Answer               | Effect                                                                                                                                                            |
| -------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `good`               | Confirms them (`user.home_confirmed_at`)                                                                                                                          |
| `gone`               | Retires them                                                                                                                                                      |
| `refused`            | Ends their sessions (`standing::refuse`) and records them as answered for. The user left this deployment, was banned at home, or its emigration gate closed to it |
| A standing not known | As `refused`                                                                                                                                                      |
| Left out             | No news of them, as for a home not reached: they stay due, and their sessions end once unconfirmed for `standing_grace_seconds`                                   |

`user.home_confirmed_at` is when their home last answered for them, or signed them in here. It
orders who is asked about next, and it is what the grace counts from for those with a session, who
are only ever recorded as answered for while they may stay.

Sessions also end when:

- this deployment's own immigration gate closes to the home;
- a home goes unreached for `standing_grace_seconds`, or leaves a user out of its answers for as
  long.

Each user's sessions end in a transaction of their own (`end_stay`): the revocation is announced to
their open streams before it commits, so a failed announcement rolls it back and they stay due for
the next pass rather than being signed out with their streams never told.

A home that leaves its users out of its answers, or never answers, keeps them due, but takes no more
of a pass than its share, so every other home's users are still asked about. **Why:** see
[design notes](design-notes.md#a-user-left-out-of-an-answer-is-no-news).

## Answering as a home

A home answers only for its users who signed in at the asker (`user_foreign_deployment`), in one
function (`standings_at`), which also decides whether a `refused` notice is still true:

- `gone` for those whose account was deleted;
- `refused` for those shut out here (banned, or a bot whose owner is banned), and for those its
  emigration gate no longer lets use the asker;
- `good` for the rest of them;
- `refused` for any other id, whatever is true of it.

So an answer reveals nothing of accounts the asker was never given.

## Account deletion

A user who deletes their account has their home send an `accountDeleted` notice to every deployment
they used (`user_foreign_deployment`). It retires them there at once. The notices are
`deliverNotice` jobs saved in the transaction that retires the account (`app::user::retire`,
`notices::queue_deleted`), one per deployment, tried again with the jobs' backoff for about a day
when a deployment is down (see [Jobs](../jobs/kinds.md#delivernotice)).

A deployment the notice never reaches within that day learns of the deletion through the standing
pass: at its next pass for a user with a session there, and, for one without, once a pass with room
to spare reaches them (above).

## Refusal

When a home's answer about one of its users to a deployment they used becomes `refused`, it sends
that deployment a `refused` notice, which ends their sessions there at once (`standing::refuse`), as
`accountDeleted` retires them at once, rather than at its next standing pass:

| Cause                                                | Queued by                                                                                                         |
| ---------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------- |
| A ban from the deployment, of them or a bot's owner  | `user_ban::ban_one` (`notices::queue_refused`), to every deployment they and their bots use                       |
| The user stops using that deployment                 | `abroad::forget_foreign_deployment` (`notices::queue_left`)                                                       |
| An emigration gate, or a list it reads, closes to it | The `tellRefused` job, saved with the change (see [Gates and lists](gates-and-lists.md#changing-gates-and-lists)) |

- Each is a `deliverNotice` job, urgent, saved in the transaction of the change, and tried as
  `accountDeleted` is.
- A deployment told is marked (`user_foreign_deployment.refused_at`) and the mark is cleared when
  the user signs in there again (`abroad::issue`), so a later ban or gate change tells nobody twice.
- Before each attempt, the delivery asks `standings_at` again: a notice no longer true (they signed
  in there again, the ban was lifted, the gate opened) is not sent, and the mark is cleared.
- A deployment that does not know the kind takes and ignores it, and ends their sessions at its next
  standing pass. A home that does not send it leaves the same to the pass.

| Notice                      | Accepted from                                                                                                                                                        |
| --------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `accountDeleted`, `refused` | Any home whose key is pinned, even one no gate admits any more (`received::Senders::AdmittedOrPinned`). It verifies against the pinned key alone and contacts no one |
| Every other notice          | Only a deployment a gate admits                                                                                                                                      |

Both are still refused from a suspended deployment (see [The directory](directory.md#suspension)).
**Why:** see
[design notes](design-notes.md#notices-that-only-take-away-are-taken-from-any-pinned-home).

## Bans

Holders of Ban users ban a foreign user from the deployment as they ban its own (`app::user_ban`;
see [Bans from the deployment](../administration/deployment-bans.md)).

- Their sessions end.
- Signing in abroad refuses them (`federationRefused`) until the ban ends or is lifted.
- The dashboard's user directory marks users of other deployments by their domain.

A home answers `refused` for a user of its own it has banned, and for their bots, and tells every
deployment they use so at once (see [Refusal](#refusal)).
