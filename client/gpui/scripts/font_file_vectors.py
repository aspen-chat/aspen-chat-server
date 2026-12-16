#!/usr/bin/env python3
"""Writes spec/font_file_vectors.json: font files made table by table, each with what both clients
read from it (`theme/fontFile.ts`, `aspen_client_core::font_file`) or the problem they refuse it
for. The files hold only the tables the readers look at (`name`, `OS/2`, `fvar`), so they are small
enough to keep as base64 and say exactly what each case tries.

    python3 client/gpui/scripts/font_file_vectors.py
"""

import base64
import json
import pathlib
import struct
import zlib

OUT = pathlib.Path(__file__).resolve().parents[3] / "spec" / "font_file_vectors.json"


def name_table(records):
    """Each record (id, value, platform=3, language=0x409, encoding=None) as Windows UTF-16, or
    Macintosh Roman for platform 1 (bytes may be given as they are)."""
    strings = []
    heads = []
    for record in records:
        id_, value = record["id"], record["value"]
        platform = record.get("platform", 3)
        language = record.get("language", 0x409 if platform == 3 else 0)
        encoding = record.get("encoding", 1 if platform == 3 else 0)
        if isinstance(value, bytes):
            data = value
        elif platform == 1:
            data = value.encode("latin-1")
        else:
            data = value.encode("utf-16-be")
        heads.append((platform, encoding, language, id_, len(data)))
        strings.append(data)
    storage = 6 + len(records) * 12
    table = struct.pack(">HHH", 0, len(records), storage)
    offset = 0
    for (platform, encoding, language, id_, length), data in zip(heads, strings):
        table += struct.pack(">HHHHHH", platform, encoding, language, id_, length, offset)
        offset += length
    return table + b"".join(strings)


def os2_table(weight, selection, length=96):
    table = bytearray(length)
    struct.pack_into(">H", table, 0, 4)
    if length >= 6:
        struct.pack_into(">H", table, 4, weight)
    if length >= 64:
        struct.pack_into(">H", table, 62, selection)
    return bytes(table)


def fvar_table(axes):
    """Each axis (tag, min, max) as 16.16 fixed point, after a 16-byte header."""
    table = bytearray(16 + len(axes) * 20)
    struct.pack_into(">HHHHH", table, 4, 16, 0, len(axes), 20, 0)
    for i, (tag, low, high) in enumerate(axes):
        at = 16 + i * 20
        table[at : at + 4] = tag.encode("ascii")
        struct.pack_into(">i", table, at + 4, round(low * 65536))
        struct.pack_into(">i", table, at + 8, round(low * 65536))
        struct.pack_into(">i", table, at + 12, round(high * 65536))
    return bytes(table)


def sfnt(tables, signature=0x00010000):
    entries = list(tables.items())
    offset = 12 + len(entries) * 16
    head = struct.pack(">IHHHH", signature, len(entries), 0, 0, 0)
    directory = b""
    data = b""
    for tag, table in entries:
        directory += tag.encode("ascii") + struct.pack(">III", 0, offset + len(data), len(table))
        data += table
    return head + directory + data


def woff(tables, stored=(), lie=()):
    """Each table deflated, but those named in `stored`, kept as they are, and those in `lie`,
    whose original length is written one byte long."""
    entries = []
    for tag, table in tables.items():
        packed = table if tag in stored else zlib.compress(table, 9)
        original = len(table) + (1 if tag in lie else 0)
        entries.append((tag, packed, original))
    offset = 44 + len(entries) * 20
    head = bytearray(44)
    head[0:4] = b"wOFF"
    struct.pack_into(">H", head, 12, len(entries))
    directory = b""
    data = b""
    for tag, packed, original in entries:
        directory += tag.encode("ascii") + struct.pack(
            ">IIII", offset + len(data), len(packed), original, 0
        )
        data += packed
    return bytes(head) + directory + data


def signed(signature):
    return struct.pack(">I", signature) + bytes(60)


def info(family, weight, style):
    return {"family": family, "weight": weight, "style": style}


CASES = [
    (
        "a static face's typographic family, weight, and italic",
        sfnt(
            {
                "name": name_table(
                    [{"id": 1, "value": "Example Semibold"}, {"id": 16, "value": "Example"}]
                ),
                "OS/2": os2_table(600, 0x1),
            }
        ),
        info("Example", 600, "italic"),
    ),
    (
        "English Windows names before other Windows names, before Macintosh ones",
        sfnt(
            {
                "name": name_table(
                    [
                        {"id": 1, "value": "Mac Name", "platform": 1},
                        {"id": 1, "value": "Nom", "language": 0x40C},
                        {"id": 1, "value": "Name"},
                    ]
                )
            },
            0x4F54544F,
        ),
        info("Name", 400, "normal"),
    ),
    (
        "another Windows language before Macintosh",
        sfnt(
            {
                "name": name_table(
                    [
                        {"id": 1, "value": "Mac Name", "platform": 1},
                        {"id": 1, "value": "Nom", "language": 0x40C},
                    ]
                )
            }
        ),
        info("Nom", 400, "normal"),
    ),
    (
        "a Macintosh name alone, its bytes past ASCII as U+FFFD",
        sfnt({"name": name_table([{"id": 1, "value": b"Mac\xa5Name", "platform": 1}])}),
        info("Mac�Name", 400, "normal"),
    ),
    (
        "a typographic family of blank text gives way to the legacy family",
        sfnt({"name": name_table([{"id": 16, "value": "   "}, {"id": 1, "value": " Legacy "}])}),
        info("Legacy", 400, "normal"),
    ),
    (
        "a name beyond the Basic Multilingual Plane, Windows' full repertoire encoding",
        sfnt({"name": name_table([{"id": 1, "value": "𝔉raktur Serif", "encoding": 10}])}),
        info("𝔉raktur Serif", 400, "normal"),
    ),
    (
        "names of other ids and other encodings are passed over",
        sfnt(
            {
                "name": name_table(
                    [
                        {"id": 4, "value": "Full Name"},
                        {"id": 1, "value": "Symbol", "encoding": 0},
                        {"id": 1, "value": "Unicode", "platform": 0},
                        {"id": 1, "value": "Family"},
                    ]
                )
            }
        ),
        info("Family", 400, "normal"),
    ),
    (
        "a variable font's weight axis and an oblique face",
        sfnt(
            {
                "name": name_table([{"id": 1, "value": "Flex"}]),
                "OS/2": os2_table(400, 0x200),
                "fvar": fvar_table([("wdth", 75, 100), ("wght", 200, 800)]),
            }
        ),
        info("Flex", [200, 800], "oblique"),
    ),
    (
        "a weight axis written backwards, with halves rounded up",
        sfnt(
            {
                "name": name_table([{"id": 1, "value": "Back"}]),
                "fvar": fvar_table([("wght", 700.5, 300.5)]),
            }
        ),
        info("Back", [301, 701], "normal"),
    ),
    (
        "a variable font without a weight axis takes its OS/2 weight",
        sfnt(
            {
                "name": name_table([{"id": 1, "value": "Wide"}]),
                "OS/2": os2_table(300, 0),
                "fvar": fvar_table([("wdth", 75, 125)]),
            }
        ),
        info("Wide", 300, "normal"),
    ),
    (
        "weights past CSS's bounds are brought within them",
        sfnt(
            {
                "name": name_table([{"id": 1, "value": "Heavy"}]),
                "fvar": fvar_table([("wght", -50, 1200)]),
            }
        ),
        info("Heavy", [1, 1000], "normal"),
    ),
    (
        "an OS/2 weight of zero is the lightest CSS has",
        sfnt({"name": name_table([{"id": 1, "value": "Zero"}]), "OS/2": os2_table(0, 0)}),
        info("Zero", 1, "normal"),
    ),
    (
        "an OS/2 table too short for fsSelection says nothing",
        sfnt({"name": name_table([{"id": 1, "value": "Short"}]), "OS/2": os2_table(900, 1, 40)}),
        info("Short", 400, "normal"),
    ),
    (
        "italic outranks oblique",
        sfnt({"name": name_table([{"id": 1, "value": "Both"}]), "OS/2": os2_table(400, 0x201)}),
        info("Both", 400, "italic"),
    ),
    (
        "a WOFF file's tables inflated",
        woff({"name": name_table([{"id": 1, "value": "Packed"}]), "OS/2": os2_table(700, 0)}),
        info("Packed", 700, "normal"),
    ),
    (
        "a WOFF table stored as it is",
        woff(
            {"name": name_table([{"id": 1, "value": "Stored"}]), "OS/2": os2_table(500, 1)},
            stored=("name", "OS/2"),
        ),
        info("Stored", 500, "italic"),
    ),
    (
        "a WOFF table that inflates to another length than it says",
        woff({"name": name_table([{"id": 1, "value": "Liar"}])}, lie=("name",)),
        "unrecognized",
    ),
    ("WOFF2", signed(0x774F4632), "woff2"),
    ("a font collection", signed(0x74746366), "collection"),
    ("not a font", signed(0x12345678), "unrecognized"),
    ("too short to be a font", bytes(4), "unrecognized"),
    ("a font with no name table", sfnt({"OS/2": os2_table(400, 0)}), "unnamed"),
    (
        "a name table with no family",
        sfnt({"name": name_table([{"id": 4, "value": "Full Name"}])}),
        "unnamed",
    ),
    (
        "a file cut short of its tables",
        sfnt({"name": name_table([{"id": 1, "value": "Cut"}])})[:40],
        "unrecognized",
    ),
    (
        "a table directory longer than the file",
        struct.pack(">IHHHH", 0x00010000, 40, 0, 0, 0),
        "unrecognized",
    ),
    (
        "a name pointing past its table",
        sfnt({"name": name_table([{"id": 1, "value": "Far"}])[:-2]}),
        "unrecognized",
    ),
]


def main():
    cases = []
    for name, file, expected in CASES:
        case = {"name": name, "file": base64.b64encode(file).decode("ascii")}
        if isinstance(expected, str):
            case["problem"] = expected
        else:
            case["info"] = expected
        cases.append(case)
    OUT.write_text(json.dumps(cases, indent=2, ensure_ascii=False) + "\n")


if __name__ == "__main__":
    main()
