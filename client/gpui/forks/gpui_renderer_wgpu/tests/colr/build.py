#!/usr/bin/env python3
"""Aspen fork: writes `aspen-colr-test.ttf`, the font `tests/colr.rs` draws.

Each letter is a color glyph over the same square, so a test knows what each pixel should be:

- `A`: COLRv1, the square filled with palette red, with a clip box.
- `B`: COLRv1, a linear gradient from red at the left to blue at the right, with a clip box.
- `C`: COLRv1, a radial gradient from red at the centre to blue at the edge, with no clip box.
- `D`: COLRv1, a sweep gradient from red to blue around the centre, with a clip box.
- `E`: COLRv1, blue composited over red with `multiply`, which leaves black, with a clip box.
- `F`: COLRv0, the square in palette green.

`m` is the square's plain outline: GPUI takes a family as a text face only if it has an `m`.

Run it with fontTools (`pip install fonttools`) from this directory; it writes the same bytes
every time.
"""

from pathlib import Path

from fontTools.colorLib.builder import buildCOLR, buildCPAL
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib.tables.otTables import CompositeMode, PaintFormat

UPEM = 1000
ADVANCE = 1000
# The square every colour glyph paints, in font units, y up.
LEFT, BOTTOM, RIGHT, TOP = 100, 0, 900, 800
RED, BLUE, GREEN = 0, 1, 2

OUT = Path(__file__).resolve().parent / "aspen-colr-test.ttf"


def square():
    pen = TTGlyphPen(None)
    pen.moveTo((LEFT, BOTTOM))
    pen.lineTo((LEFT, TOP))
    pen.lineTo((RIGHT, TOP))
    pen.lineTo((RIGHT, BOTTOM))
    pen.closePath()
    return pen.glyph()


def empty():
    return TTGlyphPen(None).glyph()


def stops(*indices):
    last = len(indices) - 1
    return {
        "Extend": "pad",
        "ColorStop": [
            {"StopOffset": i / last, "PaletteIndex": index, "Alpha": 1.0}
            for i, index in enumerate(indices)
        ],
    }


def in_square(paint):
    return {"Format": PaintFormat.PaintGlyph, "Paint": paint, "Glyph": "square"}


def solid(index):
    return {"Format": PaintFormat.PaintSolid, "PaletteIndex": index, "Alpha": 1.0}


def main():
    centre_x, centre_y = (LEFT + RIGHT) // 2, (BOTTOM + TOP) // 2
    color_glyphs = {
        "A": in_square(solid(RED)),
        "B": in_square(
            {
                "Format": PaintFormat.PaintLinearGradient,
                "ColorLine": stops(RED, BLUE),
                "x0": LEFT,
                "y0": BOTTOM,
                "x1": RIGHT,
                "y1": BOTTOM,
                "x2": LEFT,
                "y2": TOP,
            }
        ),
        "C": in_square(
            {
                "Format": PaintFormat.PaintRadialGradient,
                "ColorLine": stops(RED, BLUE),
                "x0": centre_x,
                "y0": centre_y,
                "r0": 0,
                "x1": centre_x,
                "y1": centre_y,
                "r1": (RIGHT - LEFT) // 2,
            }
        ),
        "D": in_square(
            {
                "Format": PaintFormat.PaintSweepGradient,
                "ColorLine": stops(RED, BLUE),
                "centerX": centre_x,
                "centerY": centre_y,
                "startAngle": 0.0,
                "endAngle": 360.0,
            }
        ),
        "E": {
            "Format": PaintFormat.PaintComposite,
            "SourcePaint": in_square(solid(BLUE)),
            "CompositeMode": CompositeMode.MULTIPLY,
            "BackdropPaint": in_square(solid(RED)),
        },
        "F": [("square", GREEN)],
    }
    clipped = {name: (LEFT, BOTTOM, RIGHT, TOP) for name in "ABDE"}

    glyph_order = [".notdef", "square", *color_glyphs]
    builder = FontBuilder(UPEM, isTTF=True)
    builder.setupGlyphOrder(glyph_order)
    builder.setupCharacterMap({ord("m"): "square", **{ord(name): name for name in color_glyphs}})
    glyphs = {name: empty() for name in glyph_order}
    glyphs["square"] = square()
    builder.setupGlyf(glyphs)
    # Each left side bearing is the glyph's own left edge, as TrueType requires.
    builder.setupHorizontalMetrics(
        {name: (ADVANCE, LEFT if name == "square" else 0) for name in glyph_order}
    )
    builder.setupHorizontalHeader(ascent=TOP, descent=-200)
    builder.setupNameTable(
        {
            "familyName": "Aspen COLR Test",
            "styleName": "Regular",
            "fullName": "Aspen COLR Test Regular",
            "psName": "AspenCOLRTest-Regular",
        }
    )
    builder.setupOS2(sTypoAscender=TOP, sTypoDescender=-200, usWinAscent=TOP, usWinDescent=200)
    builder.setupPost()
    builder.setupHead(created=0, modified=0)
    builder.font["COLR"] = buildCOLR(color_glyphs, clipBoxes=clipped)
    builder.font["CPAL"] = buildCPAL([[(1.0, 0.0, 0.0, 1.0), (0.0, 0.0, 1.0, 1.0), (0.0, 1.0, 0.0, 1.0)]])
    builder.save(OUT)


if __name__ == "__main__":
    main()
