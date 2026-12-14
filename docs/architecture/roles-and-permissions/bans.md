# Bans

Code: `app::ban`, `api::ban`, table `community_ban`.

A ban removes a member as removal does and refuses them every way back in, until its `until` passes
or it is lifted. Every join, invite, and bot addition passes through `app::community::add_member`,
which refuses a banned user with `banned`. Its detail carries the reason they were given.

`add_member` holds the community's row for share while it checks for a ban and adds the membership,
and a ban holds it `FOR NO KEY UPDATE` (`hold_for_count`) before anything else. So a join under way
when a ban is made finishes first and its membership is ended with the ban, and a join after it
finds the ban. `app::community`'s race tests interleave both orders on two connections, as they do
posting during a ban (below).

## Endpoints

All take Ban members.

| Endpoint                                      | Does                                                            |
| --------------------------------------------- | --------------------------------------------------------------- |
| `PUT /communities/{community}/bans/{user}`    | Bans. `201`, or `200` replacing a ban that stood.               |
| `DELETE /communities/{community}/bans/{user}` | Lifts.                                                          |
| `GET /communities/{community}/bans/{user}`    | Reads one person's standing ban, or `404` when none stands.     |
| `GET /communities/{community}/bans`           | Lists the standing bans, newest first. See [Listing](#listing). |

### Ban request fields

| Field                   | Meaning                                                |
| ----------------------- | ------------------------------------------------------ |
| `reason`                | Optional, at most `REASON_MAX_CHARS`.                  |
| `durationSeconds`       | At least a minute. Absent, the ban lasts until lifted. |
| `deleteMessagesSeconds` | 3600 or 86400. See below.                              |

### Listing

`GET /communities/{community}/bans` returns a page of at most `LIST_PAGE` (100) bans at a time,
newest first (index `community_ban_listed`), as `{data, nextCursor}`:

- `nextCursor` is the `cursor` of the page after, and `null` on the last. The read asks for one ban
  more than the page holds and gives a cursor only when it gets it, so a reader goes by `nextCursor`
  and never by how many a page holds. The client offers the next page under the list while the last
  answer gave a cursor.
- A cursor (`app::cursor`) is the place of the page's last ban, when it was made and whom it bans,
  the columns the list is ordered by. It is compared against the index as it stands, so the page
  after it is read whether or not that ban has been lifted since.
- Text that is not such a cursor, or is a cursor of another list (each names its own), is refused
  with `validation`.

### Deleting recent messages

With `deleteMessagesSeconds`, the person's messages from the last hour or day go with the ban.

- Only in the community's channels the banner may view, and their threads, as deleting them one by
  one would allow.
- This takes Manage messages besides Ban members.
- The window ends when the membership has ended, not when the ban began. Posting holds the author's
  membership row (`FOR KEY SHARE`, in `message::may_post`) before reading their access, so ending
  the membership waits for a message being posted, which the window then takes in, and a message
  posted after it is refused.

Many members can be banned at once, picked by when they joined: see [Bulk bans](bulk-bans.md).

## Replacing a ban

Banning someone already banned replaces their ban, whoever set it: a banned person is no member, so
has no rank to protect it. The client's ban dialog shows the ban standing (who set it, when, its
end, and its reason) above its fields and offers to replace it, so it is never overwritten unawares.
It reads that from the community's ban list when held, else from the one person's read, kept by
`communityBan` events and forgotten with the list when the reader loses Ban members.

A [bulk ban](bulk-bans.md) instead passes over anyone already banned, so a raid's answer never
shortens or rewords a ban that stands.

## Expiry

Every read of bans leaves out those past their `until`. The recurring job `sweepExpired` deletes
them (see [job kinds](../jobs/kinds.md)).

## Ranking

Banning ranks as removal does: only someone below the banner's highest role, never the owner.
Someone who has already left may be banned by their id. The deployment's system account is never
banned, as it is never banned from the deployment: it belongs to no community, so a ban would shut
out nothing.

## Deployment moderators

A deployment moderator's actions are logged:

| Action                   | Log entry              |
| ------------------------ | ---------------------- |
| Ban                      | `banMember`            |
| Lift                     | `liftBan`              |
| Deleting recent messages | `deleteRecentMessages` |

## Events

`communityBan` events are on the community's subject and reach holders of Ban members. A ban that
stood is announced as its deletion and then the new one.
