# Bot accounts

Code: `app::bot`, `api::bot`.

## Signing in

A bot is a user with `bot` set. It signs in only with its token:

- The server keeps the token as a SHA-256 digest (`bot_token`).
- The token begins `aspenbot_`, followed by 256 random bits signed with an HMAC under the
  deployment's token key (`signed_token::bot_token`).
- A token whose signature fails is refused without a lookup. A token held by no bot is remembered
  once rejected, as session tokens are (see [Sessions](../sign-in-and-security/sessions.md#tokens));
  one refused because its bot is banned is not, since the bot keeps it for when the ban is lifted.
- It is sent as the bearer token of every request, and as the `sessionToken` of the event stream's
  `identify`.

So everything a person may do through the API a bot may do too, under the same permissions and
limits, but for its own: a bot's per-user limits are `[rate_limits] bot_multiplier` (10) times a
person's, its sustained rate and its burst both (`RateLimiter::rate_for`), since a bot serves a
whole community. Its address's and everyone's limits are no larger.

A bot has no password, second factors, or sessions:

- Password sign-in refuses bots.
- `two_factor::Caller::ensure_person` refuses every security change and reauthentication.

## Joining communities

Bots join communities by accepting invites like anyone, or through their link (see
[Adding a bot to a community](adding-to-communities.md)). The cap on memberships does not count a
bot's (see [Owners and limits](../roles-and-permissions/owners-and-limits.md)), and a bot's event
stream reads every community it is in, with no cap of its own: a bot that serves many communities
needs all of them, by the owner's choice.

## Owners

The person who made a bot owns it (`user.bot_owner`). A bot acts for its owner.

- A person may make at most the deployment setting `bots_max_per_user` bots (see
  [Administration](../administration/index.md)).
- None may be made while `bots_enabled` is off. That leaves bots already made working.
- While either the bot or its owner is banned from the deployment, its token resolves to no one
  (`app::user_ban::shut_out`).
- Banning the owner closes the bot's streams and takes it out of its calls (see
  [Administration](../administration/index.md)).

## Endpoints

| Endpoint                   | Does                                                                                               |
| -------------------------- | -------------------------------------------------------------------------------------------------- |
| `GET /users/@me/bots`      | Lists the caller's bots                                                                            |
| `POST /users/@me/bots`     | Makes a bot. The answer carries its token, which is never shown again                              |
| `POST /bots/{bot}/token`   | Issues a new token, ending the old. Takes a recently verified sign-in (`reauthenticationRequired`) |
| `PATCH /bots/{bot}`        | Makes it public or private                                                                         |
| `PUT /bots/{bot}/transfer` | Offers it to another person (see [Handing a bot over](handing-over.md))                            |
| `DELETE /bots/{bot}`       | Deletes it                                                                                         |
| `PATCH /users/{user}`      | Changes its profile (not its username), by the bot or its owner, who does so from Bots in Settings |

**Why issuing a token needs a fresh verification:** whoever holds a stolen session could otherwise
take the bot's token.

## Announcing a bot's making and deletion

A bot's owner need share no community with it, and their devices list their bots from the `user`
records they hold, so the owner is told on their own subject:

- Making a bot publishes its `user` `create` to the owner alone (`EventScope::UserIn` with no
  communities), in the transaction that makes it; their other devices list it. Everyone else meets
  the bot as it joins their communities.
- Deleting a bot (`app::user::retire`) publishes its `user` `delete` to its own subject and to its
  owner alone in the request, so their other devices drop it, and to each community it was in as it
  leaves that community (below). Members keep its name on its old messages until the `delete`
  reaches them, and then show it as any deleted user's.

## Deleting a bot

A bot belongs to as many communities as add it, so its deletion ends no membership in the request.
Every way an account is deleted goes through `app::user::retire`, so every way a bot is:
`DELETE /bots/{bot}`, and, for a bot from elsewhere, its home's notice that it is gone or a standing
pass its home answers so (see [Federation](../federation/index.md)). An owner's deletion takes no
bot with it (below). For a bot, `retire`:

- marks it deleted, deletes its token, ends its sign-ins, and publishes `signInsEnded`, which closes
  its open event streams; its `user` `delete` rechecks its calls, which it leaves
  (`app::events::rechecks_of`). All of this is in the request's transaction.
- saves a `retireBot` job (`app::bot_retirement`), which ends its memberships fifty a step, each
  step in a transaction of its own. Each departure is announced as any is
  (`community::end_membership`, which also deletes the bot's role there), and then the bot's `user`
  `delete` to the live communities of the step. The job waits while an event about the bot is still
  being published to its communities (`announceUser`), so none hears of a change to it after hearing
  it is gone.

While the job runs, the memberships it has not reached remain, and nothing can act through them:

- The bot cannot sign in or act: its token is gone and a deleted account resolves to no one.
- Member lists and member reads leave out deleted accounts, so it is not shown among the members.
- Its commands are not offered, since `bot_command` reads only bots not deleted.
- A community's member count counts it until its membership ends.
- An event stream already open in one of those communities hears the departure and the `delete` when
  the job reaches that community. A client that loads meanwhile does not see the bot among the
  members, and the `delete` that follows removes nothing it shows.

`scripts/check_permissions.py`'s `bot_deletion_reaches_everyone` holds this with the bot in two
communities and an open stream in each.

## When the owner's account is deleted

Deleting an account (`app::user::retire`) leaves its bots working and ownerless:

- `bot_owner` is cleared, announced as their `user` update.
- A holder of the deployment permission Manage deployment settings may delete them.
- No one may issue them tokens.

## Plugins' bots

A plugin's account, its principal, is a bot no one owns, with `plugin` naming the plugin (records
carry it as `plugin`).

- It has no token.
- It acts only for its plugin.
- It goes only with its plugin (`botIsPlugin`; see [Plugins](../plugins/index.md)).

## Records

Records carry `bot`, `botOwner`, and `botPublic`. Clients mark bots wherever they are named.
