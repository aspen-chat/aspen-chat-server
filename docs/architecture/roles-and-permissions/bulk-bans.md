# Bulk bans

A bulk ban bans many accounts at once, picked by when they joined: the answer to a raid, where many
accounts join within minutes of each other. It bans from a community, by holders of Ban members (see
[Bans](bans.md)), or from the whole deployment, by holders of Ban users (see
[Bans from the deployment](../administration/deployment-bans.md)). Each account is banned exactly as
a ban of that one person would ban them.

## Where it lives

| Part                        | Code                                                                         |
| --------------------------- | ---------------------------------------------------------------------------- |
| Previews, requests, the job | `app::bulk_ban`                                                              |
| HTTP                        | `api::bulk_ban`                                                              |
| Wire types                  | `wire::bulk_ban` (`BulkBan`, `BulkBanCandidate`, `BulkBanSkip`)              |
| Stored in                   | `bulk_ban`, one row per bulk ban, and its `bulkBan` job                      |
| Each ban                    | `app::ban::ban_with` in a community, `app::user_ban::ban_one` otherwise      |
| The dialog                  | `BulkBanDialog` in the client's `features/community-settings`                |
| Entries                     | Community settings' Members (Ban members), the dashboard's Users (Ban users) |

## Endpoints

| Endpoint                                           | Does                                                   | Takes       |
| -------------------------------------------------- | ------------------------------------------------------ | ----------- |
| `GET /communities/{community}/bulk-ban-candidates` | A page of the members who joined in a window           | Ban members |
| `POST /communities/{community}/bulk-bans`          | Bans the accounts named from the community             | Ban members |
| `GET /admin/bulk-ban-candidates`                   | A page of the accounts made in a window                | Ban users   |
| `POST /admin/bulk-bans`                            | Bans the accounts named from the deployment            | Ban users   |
| `GET /bulk-bans/{ban}`                             | The bulk ban as it stands, to the one who asked for it | (asking it) |

A deletion window takes Manage messages besides in a community, and Remove content besides on the
deployment, as a ban of one person does. Each write endpoint has its own rate limit in
`rate_limits.toml`.

### The preview

The two candidate reads take `from` (required), `until` (absent for until now, otherwise after
`from`, or `bulkBanWindowEmpty`), `cursor`, and `include=users`. They answer
`{data, included, nextCursor, maxAccounts}`, earliest first, at most `LIST_PAGE` (100) rows a page,
paged by an `app::cursor` of the last row's join time and id (`CommunityBulkBanCandidates`,
`DeploymentBulkBanCandidates`).

- **A community's window** is its memberships whose `joined_at` falls in it, through
  `community_user_by_joined` (`community, joined_at, user`). Deleted accounts are left out.
- **The deployment's window** is accounts whose `created_at` falls in it, through `user_created`
  (`created_at, id`, the system account left out). A user from elsewhere has a row from the moment
  their home's assertion was first verified here, so they count from when they first arrived. Bots
  are left out: a bot is shut out while its owner is banned (`user_ban::shut_out`). Deleted accounts
  are left out.

Each row carries `skip`, the reason a ban by the caller would pass the account over, or none:

| `skip`          | When                                                                                                                                                                                    |
| --------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `caller`        | The caller                                                                                                                                                                              |
| `owner`         | The community's owner (a community's window)                                                                                                                                            |
| `systemAccount` | The system account                                                                                                                                                                      |
| `alreadyBanned` | Banned already, from the community or the deployment as the bulk ban would ban                                                                                                          |
| `outranks`      | In a community, at or above the caller's highest role (or, for a deployment moderator's ban, the caller's deployment rank); on the deployment, at or above the caller's deployment rank |

A community's reasons come from `ban::ranking`, the same function `ban::ban_with` ranks by. The
deployment's come from `user_ban::skip_sql`, which a
[community takedown](../administration/community-takedowns.md) also chooses whom to ban by, ranking
as `DeploymentAccess::require_above` does (`deployment::RANK_SQL`). Whether a deletion window would
make a community ban moderation (the window reaching channels only Moderate any community lets the
caller view) is not known before it is chosen, so the preview cannot say; the job passes over
whomever a ban then refuses.

The client reads pages until the last or until it holds `maxAccounts` rows, passed-over rows
included, and then says more joined than one bulk ban takes and to narrow the window.

### The request

`POST .../bulk-bans` takes `users`, the accounts the moderator kept, and a ban's `reason`,
`durationSeconds`, and `deleteMessagesSeconds`, checked as a ban of one person checks them
(`ban::validate`). The window is not sent: the server bans whom it is named, and judges each as a
ban of one person would.

- `users` is refused empty (`bulkBanNoAccounts`) and past `MAX_ACCOUNTS` (1000, `bulkBanTooMany`),
  counted after duplicates are dropped.
- Every ban ends at the same instant, fixed when the request is made.
- In one transaction the request inserts the `bulk_ban` row (status `running`), saves the `bulkBan`
  job (class interactive) keyed by its id, and publishes `bulkBanChanged`. It answers `202` with the
  record and `Location: /api/v1/bulk-bans/{ban}`.

## The job

`bulkBan` (`bulk_ban::step`) takes `BATCH` (50) accounts a step, in the order named, in a
transaction of its own:

1. It reads the banner's authority again: their account standing (not deleted, not banned from the
   deployment), and Ban members in the community (as a member) or Ban users on the deployment, with
   Manage messages or Remove content when there is a deletion window. When it no longer holds, the
   bulk ban is `stopped`, the accounts it had not come to are counted as passed over, and the job
   ends.
2. It drops the accounts no ban reaches: deleted, the banner, the system account, and anyone banned
   already. A standing ban is left as it was, where a ban of one person would replace it.
3. It bans each of the rest in a savepoint of its own through `ban::ban_with` or
   `user_ban::ban_one`, which rank, log moderation, queue the deletion window, end memberships, sign
   out, and announce, as for one person. A refusal (`Forbidden`, `Validation`, `NotFound`: someone
   whose rank or account changed since the preview) passes that account over; anything else fails
   the step.
4. It adds what it did to the row's `banned`, `skipped`, and `deletedMessages` counts, setting
   `done` after the last batch, and publishes the row as it then stands.

A step that fails on the job's last attempt marks the row `failed` and announces it before the
runner gives the job up. The checkpoint is the index of the next account; the counts live in the
row, written in the step's transaction, so a step retried after a rollback counts nothing twice.

`sweepExpired` deletes rows made more than `KEPT_DAYS` (7) ago whose job is gone, through the
table's key (a UUIDv7, bounded by `aspen_uuid_floor`) and the job's `(kind, key)`.

## When access is given or taken away

1. **Who can observe it, and by which routes?** The preview: holders of Ban members in the
   community, or Ban users on the deployment, over REST, with the accounts' profiles sideloaded as
   any user read gives them. The bulk ban: the one who asked for it, by `GET /bulk-bans/{ban}` and
   by `bulkBanChanged` on their own subject (`EventScope::User`). Each ban: as a ban of one person
   is observed (`communityBan` to holders of Ban members, `accountBanned` to the banned, the
   moderation log).
2. **What decides it, and where is that checked?** `require_member` and `CommunityAccess::require`
   or `DeploymentAccess::require` in each `app::bulk_ban` entry point, and again at the start of
   every step; each ban ranks itself as a ban of one person does. The read checks `banned_by` in its
   query, answering anyone else `404`.
3. **When the deciding permission is lost, what happens to what is already open?** The next step
   finds it gone and stops the job: nobody more is banned, and the banner's devices hear `stopped`.
   A batch already running finishes, as a ban of one person already sent would. Losing the community
   (removed, banned, leaving), a deleted account, or a ban from the deployment stops it too. An open
   preview is a page already read; the next page, and the request, are refused. Each ban closes the
   banned person's streams, takes them out of calls, and prunes their client as a ban of one person
   does.
4. **When it is gained, how does a client already open find out without a reload?** Ban members and
   Ban users reach clients as they always do (`access` and `deploymentAccessChanged`), which show
   the entry points then.
5. **Does every path that changes it announce it?** Every write to a `bulk_ban` row (the request,
   each step, a stop, a failure) publishes `bulkBanChanged` with the row as written. The sweep
   deletes rows no device follows any more and announces nothing; a read after it is `404`.
6. **Is it published inside the transaction that makes the change?** Yes: the request's, each
   step's, and the failure's, so a rollback is answered by `userResync` for the banner.

## What a client already holds stays in step

1. **Who holds this record, and by which routes?** The banner's devices: the device that asked (from
   the `202`), every device of theirs from `bulkBanChanged`, and any device that reads
   `GET /bulk-bans/{ban}`. Nobody else holds it.
2. **Is every field changed only through an event?** Every column is written in a transaction that
   publishes the row as it then stands.
3. **Is the caller's own state announced to their other devices?** `bulkBanChanged` is published to
   the banner's subject, so every device of theirs hears it.
4. **Counts:** absolute. Each event carries the row's totals, never increments.
5. **What does a REST read overwrite?** `RecordStore.putBulkBan` keeps whichever record is further
   along (`furtherAlong`): an ended one over a running one, and of two running, the one that has
   come to more accounts. The counts only grow and a bulk ban ends once, so this orders every record
   of one bulk ban whichever arrives last, a replayed event and a stale `202` included.
6. **What does the client infer from a parent's deletion?** Nothing: a bulk ban has no parent a
   client holds. The store keeps the latest `BULK_BANS_HELD` (20) by id and drops older ones.
7. **What does a catch-up leave out?** Nothing beyond any user-scoped event; the record is read
   again by its id when wanted.
8. **Server state changed outside the stream:** only the sweep's deletion, of records a week old.
