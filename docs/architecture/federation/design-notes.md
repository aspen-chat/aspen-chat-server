# Federation: design notes

Why federation works as it does. The how is in the [Federation pages](index.md).

## Identity and keys

- **The private key is kept in the database.** So every API server signs with the same one. The cost
  is that the database's backups are as sensitive as the key. See
  [Identity and keys](identity-and-keys.md#the-key).
- **Federation needs HTTPS.** Other deployments are reached only at `https://{domain}`, so a
  deployment at an `http` address takes no part.
- **`rotate-key --compromised` makes no handover.** A key that may be in someone else's hands
  vouches for nothing, so every deployment that pinned it must accept the new key by hand.

## Gates and lists

- **Lists keep their entries whatever a gate reads.** Switching a gate from an allow list to a block
  list never turns the allowed into the blocked. See [Gates and lists](gates-and-lists.md#lists).
- **Block lists match parent hosts on any port; allow lists match exactly.** Blocking `evil.org`
  must also block `a.evil.org` and `evil.org:8443`, while an allow list admits only what it names.
- **Changes to gates and lists sign people out within seconds.** The standing check would otherwise
  do it only at its next pass. The `shutOut` job is saved with the change.
- **The `shutOut` job decides per home, from the gates as they then stand, not per user.** A hundred
  users at a time. The `tellRefused` job decides per deployment the same way, for this deployment's
  users abroad (see [Refusal notices](#refusal-notices)).
- **The standing pass is a recurring job that passes only while a gate is open.** So opening a gate
  starts it without a restart.

### Every CORS origin is allowed

- **Every deployment allows every CORS origin.** Browsers call other deployments' APIs directly.
  Every request carries a bearer token rather than a cookie, so no origin gains anything by it. See
  [Gates and lists](gates-and-lists.md#cors).

## The directory

### An unannounced key change suspends

- **A key not reached through handovers is refused and held as `offered_key`.** A key that changes
  unannounced may mean someone else answers at its domain, so an administrator accepts it only after
  confirming the change with the other deployment's administrators. See
  [The directory](directory.md#pinning-keys).
- **While suspended, even statements that verify against the pinned key are refused.** The pinned
  key may be one that leaked (`rotate-key --compromised` at the other end). This includes
  `accountDeleted` and `refused`.
- **`follow_handovers` is bounded by `MAX_DOCUMENT_KEYS` and tries the `kid` first.** So a document
  cannot make it verify more than a few hundred signatures.
- **Documents are refreshed at each standing pass, beside the check rather than before it.** So a
  replaced key stops verifying here within about an interval, planned or not.

### Strangers

- **A deployment not yet known is recorded on first contact.** So whatever contacts strangers must
  check `admits` first.
- **Statements from unknown or unverifying senders are checked against the sender's own document
  before anything is recorded.** So a forged statement naming a stranger leaves no row and pins
  nothing.
- **Unused deployments are forgotten after thirty days.** Not one waiting on a key acceptance, and
  not one with a note.
- **A deployment on a block list cannot be forgotten.** Forgetting it would otherwise admit it
  wherever a gate blocks only those listed.

### Outbound calls

- **`PublicResolver` filters addresses as it connects.** So a name cannot pass a check and then
  resolve elsewhere.
- **`Domain::parse` refuses anything a URL would read as an address.** So no domain passes by being
  an address.
- **`[federation.development]` is refused unless `public_url` is local.** It adds trusted roots and
  allows private addresses, for `scripts/dev_federation.py`.

### Contacting statement senders

- **A statement can name any domain as its issuer, and so make this server call it.** So a sender
  that cannot be reached is refused with one detail however it failed (`deploymentUnreachable` with
  the `statementSenderUnreachable` message), with the specific failure going to the log only. An
  administrator contacting a deployment sees the specific cause instead.
- **One sender is contacted for statements at most every fifteen seconds, or a minute after a
  failure.** A statement in between is checked against whatever key that contact left pinned.

## Signing in abroad

- **The receiver reads only the issuer before verifying, and contacts it only if a gate might admit
  it.** See [Signing in abroad](signing-in-abroad.md#verifying-it).
- **An assertion that calls a bot a person, or a person a bot, is refused.** The gate checked is the
  one for the kind the assertion claims.
- **Statement ids are remembered in PostgreSQL until they expire.** So each is used once, even
  across a restart of Valkey or the server: a replayed assertion would sign its holder in again.
- **First arrivals per home per day are capped.** So a home that mints accounts cannot fill this
  deployment with them.
- **A later name this deployment would not allow leaves the held name.** So a rule this deployment
  tightened never signs anyone out, and never stands in the way of retiring or revoking them.
- **Avatars are copied, and a replaced copy is deleted once unused.** So a home cannot fill the
  host's storage by changing its avatar.
- **`/federation/icons/{icon}` sends `nosniff` and a sandboxing CSP.** It answers on the web
  client's origin.
- **A device that signs in abroad because the account uses a deployment asks `onlyWhileUsed`.**
  Every assertion the home signs records the deployment as used, and a device following another's
  first sign-in there (or starting, or replacing a session that ended) asks for one a moment after
  the word came. Had the user left the deployment meanwhile, from any device, an assertion that
  recorded it would list it again, announce it, and every device would sign in there again: the
  leave undone. Asked `onlyWhileUsed`, the home refreshes the record in one statement or refuses
  (`deploymentLeft`), so the leave and the refresh are ordered by the row and the leave always
  stands. Only the user's own choice to sign in somewhere adds a record.

## DMs and notices

- **A deployment hosts a DM only when starting it with one of its own users.** So everyone in it has
  an account on the host, where its rules (a shared community, blocks) apply. See
  [DMs across deployments](dms-and-notices.md).
- **Every statement is verified in one place, `received::receive`.**
- **Clients believe `homeId` and `homeDomain` only from the viewer's own home.** Any other
  deployment could name anyone as its user's home.

## Standing

- **One server runs a pass: the one that claims the recurring `confirmStanding` job.** See
  [Jobs](../jobs/index.md).
- **A pass is bounded: at most `MAX_DUE_PER_PASS` (5000) users and four minutes
  (`CONFIRM_BUDGET`).** Chunks not asked within the budget stay due for the next pass rather than
  counting against their home.
- **Each home gets an even share of a pass, and a minute of it (`HOME_BUDGET`).** Users due longest
  go first only within their home. Ordering every foreign user by how long they were due would let
  one home whose users stay due (it leaves them out of answers, or answers slowly) fill every pass,
  so that no other home's users were ever asked about again.
- **What a home leaves of its share is handed on to the homes that filled theirs.** Otherwise a pass
  with one busy home and many quiet ones would ask the busy home about a fraction of
  `MAX_DUE_PER_PASS` and leave the rest unused. The hand-on reads a home's users again with its
  larger share rather than from a cursor, so it is held to four reads (`SHARE_ROUNDS`), each no
  larger than the pass; what is still left goes to users without a session.
- **`MAX_DUE_PER_PASS` is a fixed constant, not a setting.** Handing shares on keeps a pass full
  whatever the homes, and the bound is what keeps a pass within its four minutes.
- **No pooled connection is held while waiting on a home.**
- **A failing home is backed off, but the grace still applies.** Its users lose their sessions at
  `standing_grace_seconds` however long the back-off.
- **Requests name at most 128 users.** So a request and its answer fit within the 24 KiB a statement
  may be. See [Standing](standing.md#limits).
- **A home answers only for users who signed in at the asker, and `refused` for any other id.** So
  an answer reveals nothing of accounts the asker was never given.
- **A pass asks about foreign users with a session here first, and about those without one only with
  the room left.** One without a session can do nothing here until their home signs them in again,
  which it refuses for a deleted or refused account, so they can wait; but a notice lost for a day
  would otherwise leave a deleted account's record standing for good. Those without a session never
  add to a pass's bound, so its cost still follows who is active.
- **A refused user is recorded as answered for (`home_confirmed_at`).** Without it, everyone who
  ever left a deployment would stay due for good and take the front of their home's share every
  pass. Those with a session are recorded only in the transaction that ends it, so a failed
  announcement leaves them due as they were.

### A user left out of an answer is no news

- **A user a valid answer leaves out is treated as when their home is not reached.** They stay due,
  and their sessions end once unconfirmed for `standing_grace_seconds`. Ending their sessions at
  once, as for an unknown standing, would sign out everyone a home leaves out by mistake or under a
  smaller cap of a newer version; treating them as confirmed would let a home keep its users here
  however it answers. The protocol says an answer may leave users out (`spec/federation.md`), and
  the grace is what a home that never answers gets, so leaving users out buys nothing.

### Notices that only take away are taken from any pinned home

- **`accountDeleted` and `refused` are accepted from any home whose key is pinned, even one no gate
  admits.** They only take away. They verify against the pinned key alone and contact no one. Every
  other notice is taken only from a deployment a gate admits. See [Standing](standing.md#refusal).

### Refusal notices

- **A home tells a deployment its user is refused there whenever its answer about them becomes
  `refused`.** The standing pass would otherwise leave a banned user acting there for up to an
  interval. One function (`standings_at`) decides both the answer and whether a notice is still
  true, so the two cannot disagree.
- **A notice is checked again before each attempt.** A delivery may wait hours for a receiver that
  is down; one that arrived after the user signed in there again would end a stay their home now
  allows.
- **A deployment told is marked, and the mark is cleared when the user signs in there again.** A
  gate change can only be told as what the gates now refuse, not as what they newly refuse, so
  without the mark every change to the gates would tell every deployment long closed of every user
  again. A user signed in there again can only have been let in by their home, so clearing the mark
  then makes the next refusal tell it again.
- **A gate change tells through a job (`tellRefused`), a batch at a time.** How many users a
  deployment is told of grows with how many used it, so it is not done in the request's transaction.

## Protocol evolution

- **Unknown enum values are treated as the most cautious known value.** An unknown `Gate` admits no
  one; a key of an unknown `KeyAlgorithm` is never used. See
  [Protocol versions](protocol-versions.md).
- **`Software` never decides anything.** It is for people to read.
- **Aspen's one capability is `assertionOnlyWhileUsed`.** Aspen is not yet used outside its
  developers' machines, so every feature before it is the baseline of version 1. It is named as a
  capability all the same, so a client knows whether the home it asks can refuse, and builds that
  predate it are told apart as the rules say.
