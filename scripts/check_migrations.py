#!/usr/bin/env python3
"""Checks that every migration's `down.sql` undoes its `up.sql`, against an empty database.

    DATABASE_URL=postgres://... scripts/check_migrations.py \\
        --pg-dump 'docker compose exec -T database pg_dump -U postgres postgres'

It applies the migrations one at a time, in the order `aspen-migrate up` does, dumping the
schema (`pg_dump --schema-only`) before each; then reverts them one at a time from the last,
checking after each that the schema is the one dumped before that migration was applied; and
then applies them all again, leaving the database migrated. A down that fails, or that leaves
behind or takes away anything of the schema, fails the check, naming the migration and the
difference. A down that loses data the up's schema held is not something a schema can show.

Two things are not compared. Extensions, which a down never drops (`scripts/check_lockstep.py
postgres-extensions`), and the order of a table's columns, since a down that puts back a column
its up dropped can only add it at the end of the table; nothing in Aspen reads columns by
position (Diesel names each column it selects).

`--pg-dump` is the command that dumps the database, to which `--schema-only` and the options
below are added; it must be a pg_dump at least as new as the server, which is why CI runs the
one in the database's own container. Without it, `pg_dump "$DATABASE_URL"`.

`--migrate` is the `aspen-migrate` binary, by default the debug build in the target directory.
"""

from __future__ import annotations

import argparse
import difflib
import os
import shlex
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# The migrator's own bookkeeping, which exists from the first migration on and so is never in
# the dump taken before it.
BOOKKEEPING = "__aspen_migrations"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--pg-dump", help="the command that dumps the database (see above)")
    parser.add_argument("--migrate", type=Path, help="the aspen-migrate binary")
    args = parser.parse_args()

    url = os.environ.get("DATABASE_URL")
    if not url:
        print("DATABASE_URL must name the database to check", file=sys.stderr)
        return 2
    pg_dump = shlex.split(args.pg_dump) if args.pg_dump else ["pg_dump", url]
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    migrate = args.migrate or target / "debug" / "aspen-migrate"

    def run_migrate(*arguments: str) -> str:
        done = subprocess.run([str(migrate), *arguments], capture_output=True, text=True)
        if done.returncode != 0:
            raise Failed(f"aspen-migrate {' '.join(arguments)} failed:\n{done.stderr}")
        return done.stdout

    def schema() -> list[str]:
        done = subprocess.run(
            [*pg_dump, "--schema-only", "--no-owner", "--no-privileges",
             f"--exclude-table={BOOKKEEPING}", "--exclude-extension=*"],
            capture_output=True, text=True,
        )
        if done.returncode != 0:
            raise Failed(f"pg_dump failed:\n{done.stderr}")
        return comparable(done.stdout)

    try:
        if "applied (0):" not in run_migrate("status").splitlines():
            raise Failed("the database has migrations applied already; the check needs an empty one")
        ids = run_migrate("list").split()
        before: dict[str, list[str]] = {}
        for id in ids:
            before[id] = schema()
            run_migrate("apply", id)
        print(f"applied {len(ids)} migrations one at a time", flush=True)
        for id in reversed(ids):
            run_migrate("down")
            after = schema()
            if after != before[id]:
                difference = "".join(difflib.unified_diff(
                    before[id], after, f"before {id}'s up", "after its down"))
                raise Failed(f"{id}'s down did not undo its up:\n{difference}")
        print(f"reverted {len(ids)} migrations one at a time, each to the schema before its up", flush=True)
        run_migrate("up")
        print("applied every migration again")
    except Failed as failure:
        print(failure, file=sys.stderr)
        return 1
    return 0


def comparable(dump: str) -> list[str]:
    """`dump`'s lines, less the `\\restrict` and `\\unrestrict` lines, whose key pg_dump chooses
    at random on every run, and with the lines between each `CREATE TABLE`'s parentheses (its
    columns and constraints) sorted, without the commas between them."""
    lines: list[str] = []
    table: list[str] | None = None
    for line in dump.splitlines(keepends=True):
        if line.startswith(("\\restrict ", "\\unrestrict ")):
            continue
        if table is not None:
            if line.startswith(")"):
                lines.extend(sorted(table))
                lines.append(line)
                table = None
            else:
                table.append(line.rstrip("\n").removesuffix(",") + "\n")
            continue
        lines.append(line)
        if line.startswith("CREATE TABLE ") and line.rstrip().endswith("("):
            table = []
    if table is not None:
        raise Failed("pg_dump's output ends inside a CREATE TABLE")
    return lines


class Failed(Exception):
    pass


if __name__ == "__main__":
    sys.exit(main())
