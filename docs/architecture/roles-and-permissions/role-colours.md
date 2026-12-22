# Role colours

## Fields

| Field   | Meaning                      |
| ------- | ---------------------------- |
| `hue`   | 0 to 359 around HSV's wheel. |
| `hoist` | The role is shown apart.     |

- Both are set with Manage roles on roles below the caller, like any other field
  (`POST /communities/{community}/roles`, `PATCH /roles/{role}`).
- Both are announced as the role's update.
- Everyone's role has neither (`everyoneRolePlain`, and a check constraint).

## Drawing a name

- A member's name is drawn in the hue of the highest role they hold that has one.
- That holds only within that community: its channels, threads, calls, and member list.
- A deployment role's hue (see [Administration](../administration/index.md)) shows everywhere and is
  drawn over any community role's.
- The server stores and sends only the hue. Clients choose how light and how strong to draw it (the
  reference client's `theme/nameColors.ts`).
- Each install may turn name colours off.

## Authors outside the member sample

A message read sideloads `include=memberships`: its authors' memberships of the communities the
messages were posted in (`app::community::read_authors_memberships`). A client can colour an author
outside the member sample without reading them one by one. Whoever may read a channel's messages may
see their authors' roles, as `read_community_member` already allows.

A new message's `create` event carries the same for its own author, beside their user record
(`included.users` and `included.userCommunities`, `app::message::publish_created`), read in the
transaction that posts it (`app::community::announced_authors_memberships`), so a reader shows
someone they have never seen with no read at all. The event goes to everyone who may view the
channel, each of whom may read both already (`GET /users/{user}` reads any live account), so it
shows no one anything new, with two differences from a read:

- The record's `onlineStatus` is always `offline`, since whose presence a reader may learn is the
  reader's own (`app::user_status::statuses_for`: not when the author blocked them), and the event
  is the same for all. A client takes an author's record from the event only when it holds none, and
  reads the presence of those it shows (`GET /users/statuses`).
- The membership's `sortIndex` is `null`, as in every record anyone but the member receives.

A client that holds the author or their membership already keeps its own, which the stream keeps
current. One it lacks may have been changed by an event it received just before the message's
(published before that change committed, so missing from what the post read); the client applies
such updates over the record it takes from the event, as it does over a REST read's.

People a client does not hold for any other reason are read a hundred at once
(`GET /users?filter[id]=`, `Limits.usersPerRead`), as `GET /users/{user}` reads one.

## Shown apart

Online holders of a role shown apart are listed under it in the member list, each under their
highest. They come first in the sample (see [Members](members.md)).

## Access

Neither field grants anything.

- Who sees a community role's hue is who sees its roles: its members and deployment moderators,
  through the reads and events in [Access checks](access-checks.md).
- A member who leaves or is removed takes the community, its roles with it, out of their store.
