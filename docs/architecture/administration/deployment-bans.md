# Bans from the deployment

A ban from the deployment stops someone using it at all: its own users and visitors from elsewhere
alike.

## Where it lives

| Part             | Code                                           |
| ---------------- | ---------------------------------------------- |
| Bans             | `app::user_ban` (`shut_out`, `BANNED_SQL`)     |
| Stored on        | `user.banned_at`, `ban_reason`, `banned_until` |
| Ending calls     | `app::voice::kick_everywhere`                  |
| Closing streams  | `FeedEvent::ends`                              |
| Refusing sign-in | `app::user_ban::admit_sign_in`                 |

## Endpoints

`PUT /admin/users/{user}/ban` bans. It answers `201`, or `200` when it replaces a ban that stood.
`DELETE` on the same path lifts, and `GET` reads the ban standing, or answers `404` when none does;
it takes Ban users. The ban dialog reads it as it opens and, when a ban stands, shows its reason and
end above its fields and offers to replace it, so a moderator never overwrites one unawares.

| Field                   | Meaning                                                                                                                                         |
| ----------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| `reason`                | Optional                                                                                                                                        |
| `durationSeconds`       | Optional end                                                                                                                                    |
| `deleteMessagesSeconds` | 3600 or 86400. Their messages anywhere on the deployment, DMs included, from the last hour or day go with the ban. Takes Remove content besides |
| `withOwner`             | For a bot: ban its owner too                                                                                                                    |

Many accounts can be banned at once, picked by when they were made: see
[Bulk bans](../roles-and-permissions/bulk-bans.md).

## Who may ban

- Both banning and lifting take Ban users.
- They rank by deployment roles. Only someone whose highest role is below the banner's is banned,
  has their ban replaced, or has it lifted.
- Never the banner, and never the system account.
- So a ban of someone who outranks the caller is not theirs to lift.

## What a ban does

1. Revokes every sign-in they hold.
2. Publishes `accountBanned`, with its reason and end, to their own subject.
3. The event feed then closes each of their streams (`FeedEvent::ends`, close code 4410).
4. Takes them out of every call (`app::voice::kick_everywhere`). A join not yet reported is removed
   as its report is applied.
5. Sends `accountBanned` to each bot they own too, closing its streams and taking it out of its
   calls.

## While it stands

A ban stands from when it is made until it ends (`user_ban::BANNED_SQL`).

- Every sign-in is refused with `deploymentBanned`, with the reason and end in its detail. A
  password sign-in learns so before any second factor is asked for.
- A session's refresh is refused as an unknown refresh token, so the app signs out, and signing in
  again tells of the ban.
- Giving a bot a token (making it, a new token, a handover) is refused while it is shut out.
- Any token still held resolves to no one.
- Bot tokens resolve to no one while the bot is banned itself or its owner is
  (`user_ban::shut_out`). The bot keeps its tokens, and they work again once the ban is lifted.
- The other deployments they and their bots use are sent a `refused` notice, which ends their
  sessions there, and are told `refused` when they ask after them (see
  [Standing](../federation/standing.md#refusal)).
- They stay in their communities, so their name and what they posted still show.

## Sign-ins under way when a ban is made

Every path that creates or renews a sign-in (password and second-factor sign-ins, passkeys, identity
providers, device links, signing in abroad, token refresh, and a bot's token) passes through
`user_ban::admit_sign_in` inside the transaction that writes it. It locks the user's row `FOR SHARE`
(and a bot's owner's after it) and reads the ban after the lock. A ban locks the row `FOR UPDATE`
before revoking sign-ins, so the two take turns:

- A ban that commits first is seen, and the sign-in is refused.
- A sign-in that holds the row first commits, and the ban, waiting on it, then revokes what it made.

No sign-in made while a ban was being made survives it, which matters once the ban is lifted: a
sign-in that slipped past would work again then. `admit_sign_in`'s database test interleaves a
sign-in and a ban on two connections.

## Logging and the directory

- Each ban and lift is in the moderation log (`banUser`, `liftUserBan`).
- The user directory takes `filter[banned]=true` and gives each standing ban as `ban` (see
  [The dashboard](dashboard.md#directories)).

## Foreign users

Holders of Ban users ban a foreign user as they ban the deployment's own. See
[Standing](../federation/standing.md#bans) for how this works with federation.
