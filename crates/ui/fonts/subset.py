# /// script
# dependencies = ["fonttools"]
# ///

"""
Writes the editor's fonts from the upstream releases in upstream/, cut to what the editor draws.

Each text face is cut down as follows.

  - It keeps only the scripts and symbols in TEXT.
  - Its `opsz` axis is fixed at the size that egui draws.
  - Its `wght` axis is cut to the regular and semibold weights, and JetBrains Mono's reaches bold for a terminal.

Phosphor keeps only the glyphs that `icon.rs` names, and gains DRAWN and FILLED, which Phosphor's regular lacks.

Noto Sans Symbols 2 is cut in two from the symbols of SYMBOLS, by the Emoji properties of upstream/emoji-data.txt.

  - NotoSansSymbols2.ttf keeps the symbols that have no emoji form, such as ✢ and braille. Every face ends in it.
  - NotoSansSymbols2-Text.ttf keeps the symbols that are text by default and have an emoji form, such as ✳ and ⚠.
    Only a terminal's faces end in it, so a file's ✳️ keeps its color.
  - Neither keeps a symbol that is an emoji by default, such as ✅, which the system's color emoji draw.

The editor embeds the TrueType files written here. STIX Two Math or the system's fonts draw what these fonts lack.

Run with `uv run crates/ui/fonts/subset.py` after a change to `icon.rs` or to an upstream font.
"""

import re
import sys
from io import BytesIO
from pathlib import Path

from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

HERE = Path(__file__).resolve().parent
UPSTREAM = HERE / "upstream"
ICONS = HERE.parent / "src" / "icon.rs"

# Latin, Greek and Cyrillic, punctuation, currency, letterlike symbols, arrows, math, technical symbols such as ⌘, box
# drawing, geometric shapes, dingbats and the math brackets such as Lean's ⟨ ⟩.
TEXT = [
    (0x20, 0x7E),
    (0xA0, 0x52F),
    (0x1E00, 0x1FFF),
    (0x2000, 0x23FF),
    (0x2500, 0x25FF),
    (0x2700, 0x27FF),
    (0x2B00, 0x2BFF),
    (0xFFFD, 0xFFFD),
]

# Arrows, technical symbols, control pictures such as ␟, OCR symbols such as ⑂, enclosed alphanumerics, geometric shapes,
# miscellaneous symbols, dingbats, braille and the arrows past them, which a terminal's spinners and prompts draw from.
SYMBOLS = [
    (0x2190, 0x21FF),
    (0x2300, 0x23FF),
    (0x2400, 0x24FF),
    (0x25A0, 0x25FF),
    (0x2600, 0x27BF),
    (0x2800, 0x297F),
    (0x2B00, 0x2BFF),
]

# Each upstream font, the file that is cut from it, the axes fixed or cut, and the kind of glyphs that the file keeps.
FONTS = [
    ("Inter", "Inter", {"opsz": 14, "wght": (400, 600)}, "text"),
    ("JetBrainsMono", "JetBrainsMono", {"wght": (400, 700)}, "text"),
    ("Phosphor", "Phosphor", {}, "icons"),
    ("NotoSansSymbols2", "NotoSansSymbols2", {}, "symbols"),
    ("NotoSansSymbols2", "NotoSansSymbols2-Text", {}, "text symbols"),
]


# Phosphor's grid, on which a stroke is 64 units wide with round ends.
STROKE = 64

# The lens of Phosphor's magnifying glasses, whose plus and minus span 288 to 608 across and 352 to 672 up.
LENS = 0xE30C

# Each glyph that is drawn here: its codepoint, past the last of Phosphor's, the glyph that it draws on, and its strokes,
# each from one point to another on Phosphor's grid, whose y grows upward.
DRAWN = [
    # A magnifying glass with a 1 in its lens, for Actual Size, whose stem and flag are as wide as a plus's bars. Its
    # proportions follow the 1 that macOS draws in a lens, measured from a screenshot of it.
    #
    # - It is 0.6 of the lens's inner diameter high and half as wide as it is high.
    # - Its box is centered on the lens's center from top to bottom.
    # - Across, the area of its strokes is centered on the lens's center, so the stem stands right of center by as much
    #   as the flag pulls left.
    (0xEF00, LENS, [((464, 368), (464, 656)), ((464, 656), (376, 584))]),
]


def stroke(pen: TTGlyphPen, start: tuple[int, int], end: tuple[int, int]) -> None:
    """Draws the line from `start` to `end`, STROKE wide with round ends, as one clockwise contour."""
    (ax, ay), (bx, by) = start, end
    length = ((bx - ax) ** 2 + (by - ay) ** 2) ** 0.5
    r = STROKE / 2
    # Along the line, and to its right, each as long as the radius of an end.
    dx, dy = (bx - ax) / length * r, (by - ay) / length * r
    nx, ny = dy, -dx

    def at(x: float, y: float) -> tuple[int, int]:
        return round(x), round(y)

    # Clockwise, which TrueType fills: down the right side, round the far end, back up the left and round the near end.
    pen.moveTo(at(ax + nx, ay + ny))
    pen.lineTo(at(bx + nx, by + ny))
    pen.qCurveTo(at(bx + nx + dx, by + ny + dy), at(bx + dx, by + dy))
    pen.qCurveTo(at(bx - nx + dx, by - ny + dy), at(bx - nx, by - ny))
    pen.lineTo(at(ax - nx, ay - ny))
    pen.qCurveTo(at(ax - nx - dx, ay - ny - dy), at(ax - dx, ay - dy))
    pen.qCurveTo(at(ax + nx - dx, ay + ny - dy), at(ax + nx, ay + ny))
    pen.closePath()


# Each glyph of Phosphor's fill weight that is kept: its codepoint, past the last of Phosphor's, and its codepoint in
# the fill weight.
FILLED = [
    # bell-simple
    (0xEF01, 0xE0D0),
    # hourglass, and its high, low and medium levels of sand
    (0xEF02, 0xE2B2),
    (0xEF03, 0xE2B4),
    (0xEF04, 0xE2B6),
    (0xEF05, 0xE2B8),
]


def fill(font: TTFont) -> None:
    """Adds each glyph of FILLED that `icon.rs` names to `font`."""
    codes = set(icons())
    filled = TTFont(UPSTREAM / "Phosphor-Fill.ttf")
    cmap, glyphs = filled.getBestCmap(), filled.getGlyphSet()
    for code, source in FILLED:
        if code not in codes:
            continue
        pen = TTGlyphPen(glyphs)
        glyphs[cmap[source]].draw(pen)
        name = f"uni{code:04X}"
        glyph = pen.glyph()
        glyph.recalcBounds(font["glyf"])
        font["glyf"][name] = glyph
        advance, _ = filled["hmtx"][cmap[source]]
        font["hmtx"][name] = (advance, glyph.xMin)
        font.setGlyphOrder(font.getGlyphOrder() + [name])
        for table in font["cmap"].tables:
            table.cmap[code] = name


def draw(font: TTFont) -> None:
    """Adds each glyph of DRAWN that `icon.rs` names to `font`, which keeps the glyph that it draws on."""
    codes = set(icons())
    cmap = font.getBestCmap()
    glyphs = font.getGlyphSet()
    for code, base, strokes in DRAWN:
        if code not in codes:
            continue
        pen = TTGlyphPen(glyphs)
        glyphs[cmap[base]].draw(pen)
        for start, end in strokes:
            stroke(pen, start, end)
        name = f"uni{code:04X}"
        glyph = pen.glyph()
        # The font's bounds are kept as Phosphor's, so only the glyph's own are reckoned.
        glyph.recalcBounds(font["glyf"])
        font["glyf"][name] = glyph
        # A renderer moves a glyph by its side bearing less its least x, so the two must agree.
        advance, _ = font["hmtx"][cmap[base]]
        font["hmtx"][name] = (advance, glyph.xMin)
        font.setGlyphOrder(font.getGlyphOrder() + [name])
        for table in font["cmap"].tables:
            table.cmap[code] = name


def icons() -> list[int]:
    """Every codepoint named in `icon.rs`."""
    codes = [
        int(code, 16)
        for code in re.findall(r'= "\\u\{([0-9a-f]+)\}";', ICONS.read_text())
    ]

    assert codes, f"{ICONS} must name at least one glyph"
    return codes


def cut(name: str, axes: dict, unicodes: list[int]) -> TTFont:
    """The upstream font `name` with `axes` fixed or cut and only the glyphs for `unicodes` and their features."""
    font = TTFont(UPSTREAM / f"{name}.ttf", recalcTimestamp=False)
    head = font["head"]
    bounds = (head.xMin, head.yMin, head.xMax, head.yMax)
    if axes:
        # Reloaded, since the subsetter fails on the tables that the instancer leaves partly loaded.
        instance = BytesIO()
        instancer.instantiateVariableFont(font, axes, inplace=True)
        font.save(instance)
        font = TTFont(instance, recalcTimestamp=False)
    options = Options()
    options.layout_features = ["*"]
    options.name_IDs = ["*"]
    options.notdef_outline = True
    subsetter = Subsetter(options)
    subsetter.populate(unicodes=unicodes)
    subsetter.subset(font)
    # The upstream bounds, since egui places each glyph by them, and those of fewer glyphs would move it.
    font["head"].xMin, font["head"].yMin, font["head"].xMax, font["head"].yMax = bounds
    font.recalcBBoxes = False
    font.recalcTimestamp = False
    return font


def codes(ranges: list[tuple[int, int]]) -> list[int]:
    return [code for start, end in ranges for code in range(start, end + 1)]


def emoji(prop: str) -> set[int]:
    """Every codepoint that has the property `prop` in emoji-data.txt."""
    found = set()
    for line in (UPSTREAM / "emoji-data.txt").read_text().splitlines():
        match = re.match(r"([0-9A-F]+)(?:\.\.([0-9A-F]+))?\s*;\s*(\w+)", line)
        if match and match[3] == prop:
            found.update(range(int(match[1], 16), int(match[2] or match[1], 16) + 1))
    assert found, f"emoji-data.txt must give {prop} to at least one codepoint"
    return found


def main() -> None:
    symbols = set(codes(SYMBOLS))
    pictographs, presented = emoji("Emoji"), emoji("Emoji_Presentation")
    codes_by_kind = {
        "text": codes(TEXT),
        "icons": icons(),
        "symbols": sorted(symbols - pictographs),
        "text symbols": sorted(symbols & (pictographs - presented)),
    }
    for upstream, name, axes, kind in FONTS:
        font = cut(upstream, axes, codes_by_kind[kind])
        if kind == "icons":
            draw(font)
            fill(font)
        font.save(HERE / f"{name}.ttf")
        print(
            f"{name}: {(HERE / f'{name}.ttf').stat().st_size:,} bytes", file=sys.stderr
        )


if __name__ == "__main__":
    main()
