# Reverification and security settings

## Recent verification

A sign-in records when it last proved who its user is, in `refresh_token.verified_at`: the moment it
was made for a password, a passkey, or a second factor, and for a sign-in through an
[identity provider](identity-providers.md#signing-in) the provider's `auth_time` (never later than
now), or never when it sent none.

These changes need that to be within `[auth] reverify_seconds`, or they answer
`reauthenticationRequired`:

- Adding or removing a factor.
- New recovery codes.
- Deleting the account.
- Changing the password of an account with two-factor sign-in on.

Other features ask for it too: giving a sign-in by a
[device link](device-links.md#who-may-give-a-sign-in), and signing out everywhere else
([Sessions](sessions.md#what-signs-out-other-sign-ins)).

## Refreshing it

`POST /auth/reauthenticate` refreshes `verified_at`:

- With the password.
- With a code, when two-factor sign-in is on.

A passkey `reauthenticate` ceremony does the same (see [Passkeys](passkeys.md)). So does a
`reauthenticate` flow through a linked identity provider (see
[Identity providers](identity-providers.md#verifying-again)).

## Security settings endpoints

Only the user themself may use these:

- `/users/{user}/security`
- `/users/{user}/totp` (with `/confirmation`)
- `/users/{user}/passkeys/{passkey}`
- `/users/{user}/recovery-codes`

A session that still owes a second factor can reach them (see
[Requiring a second factor](second-factors.md#requiring-a-second-factor)).

## Keeping open settings current

`GET /users/{user}/security` answers the whole overview: whether two-factor sign-in is on, the
authenticator app, the passkeys with when each was last used, how many recovery codes remain,
whether the account has a password, and its linked identities with when each was last used. No event
carries any of it. `securityChanged { user }`, published to `EventScope::User` by
`two_factor::announce`, says only that something in it changed, and every device showing the
settings reads them again. It is published inside the transaction of each write to what the overview
reads, so a rollback is answered by `userResync`:

- an authenticator app confirmed or removed, and a passkey added, renamed, or removed
  (`two_factor::factor_added` and `factor_removed`, and `passkey::rename`);
- new recovery codes, and a recovery code spent signing in or verifying again;
- a passkey used, which stamps when it last was (`passkey::record_use`), and an identity used to
  sign in (`identity::used`);
- an identity linked or unlinked;
- a password changed or set, and a password reset by email, which also takes the factors added in
  the last week (`two_factor::remove_recent`).

Some changes publish nothing:

- An authenticator app begun but not confirmed, which the overview does not show.
- `verifiedUntil`, which is each sign-in's own; the device that verified again reads it.
- `required`, the deployment setting, which reaches open streams as the deployment settings do (see
  [Requiring a second factor](second-factors.md#requiring-a-second-factor)).
- A deleted account, whose streams end with it.
- A provider an operator removes or renames, which changes the overview of every account linked to
  it. Removing one deletes its links in a job (see
  [Identity providers](identity-providers.md#when-access-is-given-or-taken-away)); a panel open
  meanwhile shows the link until it next reads.

`scripts/check_permissions.py`'s `security_changes` scenario hears it on another open device for an
authenticator app confirmed and removed, recovery codes made and spent, and a password changed. The
`passkeys` scenario hears it for a passkey renamed and removed, and `identity_providers` for an
identity linked and unlinked.
