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

A union told apart by a field whose option holds fields of its own is written by `build.rs` as a
schema named for the union and the option (`PasskeyCeremonyOutcomePasskeyAdded`); the baseline
names each such option the same way, with what it requires beside the field, so `--late` reaches
an option's property as `PasskeyCeremonyOutcomePasskeyAdded.recoveryCodes`. `option_schemas`
follows `build.rs`'s `tagged_union`, `without_tag`, and `option_schema_name`.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

import yaml

HERE = Path(__file__).resolve().parent
BASELINE = HERE / "baseline.json"


def type_name(name: str) -> str:
    """`build.rs`'s `type_name`: the name, made UpperCamelCase where it is not alphanumeric."""
    return name if re.fullmatch(r"[A-Za-z0-9]*", name) else upper_camel(name)


def upper_camel(text: str) -> str:
    """`heck`'s UpperCamelCase for the names here: words split at `_`, `-`, and where a lower
    letter or a digit meets an upper one, each word capitalized."""
    words = re.findall(r"[A-Z]+(?![a-z])|[A-Z]?[a-z0-9]+|[A-Z]", text)
    return "".join(word[:1].upper() + word[1:].lower() for word in words)


def only_value(schema: dict) -> str | None:
    if "enum" in schema:
        values = schema["enum"]
        return values[0] if len(values) == 1 and isinstance(values[0], str) else None
    value = schema.get("const")
    return value if isinstance(value, str) else None


def union_options(schema: dict) -> list[dict]:
    return [
        option
        for key in ("oneOf", "anyOf")
        for option in schema.get(key, [])
        if option.get("type") != "null"
    ]


def option_parts(option: dict) -> list[dict]:
    return option.get("allOf", [option])


def without_tag(part: dict, tag: str) -> dict | None:
    if "properties" not in part:
        return part
    properties = {name: value for name, value in part["properties"].items() if name != tag}
    if not properties:
        return None
    required = [name for name in part.get("required", []) if name != tag]
    return {**part, "properties": properties, "required": required}


def option_schemas(schemas: dict) -> dict[str, dict]:
    """The schemas `build.rs` writes for the options of unions told apart by a field."""
    written = {}
    for name, schema in schemas.items():
        options = union_options(schema)
        if len(options) < 2:
            continue
        tags = [
            {
                field: only_value(value)
                for part in option_parts(option)
                for field, value in part.get("properties", {}).items()
                if only_value(value) is not None
            }
            for option in options
        ]
        tag = next(
            (
                field
                for field in tags[0]
                if all(field in of_option for of_option in tags)
                and len({of_option[field] for of_option in tags}) == len(tags)
            ),
            None,
        )
        if tag is None:
            continue
        for option, of_option in zip(options, tags):
            parts = [
                part
                for part in (without_tag(part, tag) for part in option_parts(option))
                if part is not None
            ]
            if len(parts) == 1 and "$ref" not in parts[0]:
                written[type_name(name) + upper_camel(of_option[tag])] = parts[0]
    return written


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
    schemas = {**schemas, **option_schemas(schemas)}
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
