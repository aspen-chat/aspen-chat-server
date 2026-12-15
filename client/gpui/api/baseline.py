#!/usr/bin/env python3
"""Writes `baseline.json`: the properties each component schema of an `openapi.yaml` requires, as
the oldest deployment the GPUI client reads writes them.

A client may be newer than the deployment it talks to (`spec/federation.md`), so a property a
schema requires now may be one an older deployment never sends. `build.rs` reads the baseline and
makes every property a schema requires beyond it one that may be absent (`Option`, or
`Option<Option<T>>` where `null` means something else), so the code reading it must say what its
absence shows, and a read from an older deployment never fails for want of it.

Move the baseline forward only when no deployment older than the document it is written from is
still read: `baseline.py <that deployment's openapi.yaml>`. `--late Schema.property` leaves a
property out of the baseline, for one the document requires that a deployment still read leaves
out. PyYAML (`python3-yaml`) is the one dependency.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

import yaml

HERE = Path(__file__).resolve().parent
BASELINE = HERE / "baseline.json"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("document", type=Path, help="the openapi.yaml to take the baseline from")
    parser.add_argument(
        "--late",
        action="append",
        default=[],
        metavar="SCHEMA.PROPERTY",
        help="a required property a deployment still read leaves out",
    )
    arguments = parser.parse_args()
    schemas = yaml.safe_load(arguments.document.read_text())["components"]["schemas"]
    late: set[tuple[str, str]] = set()
    for named in arguments.late:
        schema, _, field = named.partition(".")
        if field not in schemas.get(schema, {}).get("required", []):
            print(f"{named} is no property the document requires", file=sys.stderr)
            return 1
        late.add((schema, field))
    baseline = {
        name: sorted(
            field for field in schema.get("required", []) if (name, field) not in late
        )
        for name, schema in sorted(schemas.items())
    }
    lines = [f"  {json.dumps(name)}: {json.dumps(fields)}" for name, fields in baseline.items()]
    BASELINE.write_text("{\n" + ",\n".join(lines) + "\n}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
