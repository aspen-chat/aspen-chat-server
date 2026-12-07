# Raising the PostgreSQL minimum

The minimum, and why it is what it is, are under PostgreSQL version in `AGENTS.md`. This page is
when to propose raising it and what to change when the owner decides to.

## When

Raise it when code needs something a later version added: a function, a piece of syntax, an option
of a statement, or planner behaviour a query relies on to stay bounded. PostgreSQL's documentation
and release notes name the version that added each; look it up for anything the migrations and
queries do not already use, rather than trusting that the development database has it. Propose
raising it, too, once the minimum's support ends: PostgreSQL supports each major version for five
years, and its [versioning policy](https://www.postgresql.org/support/versioning/) gives each one's
end.

A higher minimum makes every operator upgrade their database before they can upgrade Aspen, so put
it to the owner with the feature and what would work on the current minimum instead, and raise it
only on their decision.

## What changes

1. Raise the image of `docker-compose.yaml`'s `database` service, which is the minimum.
2. Run `python3 scripts/check_lockstep.py postgres-minimum`, and change each place it names to
   agree: the operator guide, CI's service containers, the checks' images, Ultra Lite's bundled
   PostgreSQL (which is never older), `deploy/aws`, and the sentence under PostgreSQL version in
   `AGENTS.md`.
3. Give the reason under PostgreSQL version in `AGENTS.md` and in the operator guide's PostgreSQL
   row (`docs/operators/installing/1-services.md`), naming the feature that needs it.
