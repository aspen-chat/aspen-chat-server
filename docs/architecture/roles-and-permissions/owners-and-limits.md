# Owners and limits

## The owner

The community's `owner` holds every permission and is above every role.

- Only the owner may delete the community or hand it on (`PUT /communities/{community}/owner`).
- The owner cannot leave until they have handed it on.

### Naming an owner from the terminal

`aspen-chat-server communities unowned|set-owner <community> <username>` lists the communities with
no owner and names one. A community has none when its owner's account was deleted with nobody left
to take it, or when the `community_owners` migration found no member whose account still existed. It
is announced as a handover is (`app::role::set_owner`).

### When an owner's account is deleted

`app::user::retire` passes each community they own to the member whose highest role ranks highest,
the earliest to join among equals.

- Left out: bots, the system account, and anyone deleted or banned from the deployment.
- The new owner is told so by the system account.
- A community with nobody left is left without an owner.

## Deleted communities

A deleted community keeps its rows but counts for nothing wherever memberships are read.
`app::community::live` is the subquery those reads keep to. For a deleted community:

- its members find nothing of it in search (`Visibility` drops it);
- it shares nothing for DMs or presence;
- it does not count toward the membership cap;
- event streams no longer read it (`app::events::memberships`);
- its invites read as not found and join nobody;
- `app::community::add_member` refuses every way in. It holds the community's row until the
  membership commits, so a deletion beside it waits.

A moderator's takedown from the dashboard may erase those rows instead (see
[Community takedowns](../administration/community-takedowns.md)).

## Caps

| Cap                                             | Limit | Constant                          |
| ----------------------------------------------- | ----- | --------------------------------- |
| Roles, everyone's and bots' included            | 250   | `app::community::MAX_ROLES`       |
| Channels and categories together, threads aside | 500   | `MAX_CHANNELS_AND_CATEGORIES`     |
| Invites that are neither revoked nor expired    | 1000  | `app::invite::MAX_ACTIVE_INVITES` |

Each addition counts inside its transaction with the community's row held
(`app::community::hold_for_count`). Additions at once take turns. One past the cap is refused with a
`validation` detail naming it.

A user belongs to at most `[limits] max_communities_per_user` communities (500 by default), deleted
ones aside. Every caller of `app::community::add_member` says whether the addition counts
(`MembershipCap`): joining by invite, joining through a registration invite, and making a community
are counted, with the user's row held (`FOR NO KEY UPDATE`), so two of one person's joins at once
take turns too. It holds the user's row before anything holds a community's, the order every way in
takes the two. Adding a bot may hold the community first (to count the role it is given), but takes
no lock on the bot's row beyond its membership's reference, which a join's hold allows, so a bot
joining by invite at the same moment waits on the community rather than deadlocking, as a test in
`app::community` holds.

Bots and plugins' principals are exempt (`CapExemption`), since a bot serves many communities as no
person does, and `add_member` refuses an exemption for anyone but a bot. What is about a bot reaches
its communities through a job, a batch at a time, rather than in the request that changes it (see
[Events about a user](../event-routing/publishing.md#events-about-a-user)).

A channel keeps at most 250 pinned messages (`app::message::MAX_PINS`), counted with the channel's
row held.
