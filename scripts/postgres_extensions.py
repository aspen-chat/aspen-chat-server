"""The PostgreSQL extensions the migrations create, read from the migrations themselves.

    scripts/postgres_extensions.py

prints them, one per line, which CI's cache of the bundled PostgreSQL is keyed by.

Ultra Lite's bundled PostgreSQL is built with exactly these (`scripts/package_ul.py`), and
`scripts/check_lockstep.py` holds the operator guide to them, so a migration that creates a new one
is the only place it needs writing.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
MIGRATIONS = REPO / "migrate" / "src" / "migrations"
# SQL has no parser in Python's standard library; the statement is matched whole after comments
# are taken out, and a hand-written migration's Rust is read for the same statement in its strings.
CREATE_EXTENSION = re.compile(r"\bCREATE\s+EXTENSION\s+(IF\s+NOT\s+EXISTS\s+)?\"?(\w+)\"?", re.I)


def without_sql_comments(text: str) -> str:
    return re.sub(r"/\*.*?\*/", " ", re.sub(r"--[^\n]*", " ", text), flags=re.S)


def sources() -> list[Path]:
    """Every file a migration runs: each `up.sql` and `down.sql`, and each hand-written `mod.rs`."""
    migrations = sorted(p for p in MIGRATIONS.iterdir() if p.is_dir())
    if not migrations:
        raise RuntimeError(f"{MIGRATIONS} holds no migrations")
    return [source for migration in migrations for source in sorted(migration.iterdir())
            if source.suffix in (".sql", ".rs")]


def text_of(source: Path) -> str:
    text = source.read_text(encoding="utf-8")
    return without_sql_comments(text) if source.suffix == ".sql" else text


def created() -> dict[str, Path]:
    """Each extension an up migration creates, and the first migration file that creates it."""
    found: dict[str, Path] = {}
    for source in sources():
        if source.name != "down.sql":
            for made in CREATE_EXTENSION.finditer(text_of(source)):
                found.setdefault(made[2].lower(), source)
    return found


if __name__ == "__main__":
    sys.stdout.write("".join(f"{name}\n" for name in sorted(created())))
