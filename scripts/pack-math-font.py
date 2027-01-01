"""Packs STIX Two Math for src/math/font.rs. Needs fontTools 4.60 and the upstream font.

    python3 scripts/pack-math-font.py STIXTwoMath-Regular.otf

https://github.com/stipub/stixfonts/blob/v2.13b171/fonts/static_otf/STIXTwoMath-Regular.otf

The output is one zlib stream of variable-length integers: three counts, the metrics of each
glyph, all path steps, all path coordinates, the character map, then the larger forms and pieces
of each stretchable character.
"""
import hashlib
import re
import sys
import zlib
from pathlib import Path

from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.ttLib import TTFont

SOURCE = "3a5f3f26f40d5698b3c62dd085d48d6663696a3f80825aab8b553d5097518e8c"
RANGES = [(0x21, 0x7E), (0xA1, 0x17F), (0x391, 0x3A9), (0x3B1, 0x3C9), (0x1D400, 0x1D5D3),
          (0x1D670, 0x1D755), (0x1D7CA, 0x1D7EB), (0x1D7F6, 0x1D7FF)]
STEPS = {"moveTo": 0, "lineTo": 1, "curveTo": 2}

root = Path(__file__).parent.parent
data = Path(sys.argv[1]).read_bytes()
if hashlib.sha256(data).hexdigest() != SOURCE:
    sys.exit("This is not STIX Two Math 2.13b171")
font = TTFont(sys.argv[1])
cmap, outlines, advances = font.getBestCmap(), font.getGlyphSet(), font["hmtx"]
info, variants = font["MATH"].table.MathGlyphInfo, font["MATH"].table.MathVariants
symbols = "".join((root / "src/math" / name).read_text(encoding="utf-8") for name in ("symbols.rs", "parse.rs"))
wanted = {c for a, b in RANGES for c in range(a, b + 1)} | {ord(c) for c in symbols if ord(c) > 0x7F}
wanted.update(int(hexadecimal, 16) for hexadecimal in re.findall(r"\\u\{([a-fA-F0-9]+)\}", symbols))
characters = sorted(wanted & cmap.keys())
if missing := sorted({ord(c) for c in symbols if ord(c) > 0x7F} - cmap.keys()):
    sys.exit("Not in the font: " + " ".join(map(chr, missing)))


def values(coverage, records):
    return {glyph: record.Value for glyph, record in zip(coverage.glyphs, records)}


italics = values(info.MathItalicsCorrectionInfo.Coverage, info.MathItalicsCorrectionInfo.ItalicsCorrection)
attach = values(info.MathTopAccentAttachment.TopAccentCoverage, info.MathTopAccentAttachment.TopAccentAttachment)
names = list(dict.fromkeys(cmap[c] for c in characters))
index = {name: i for i, name in enumerate(names)}


def add(name):
    if name not in index:
        index[name] = len(names)
        names.append(name)
    return index[name]


def unsigned(*numbers):
    out = bytearray()
    for n in numbers:
        while n > 127:
            out.append(n & 127 | 128)
            n >>= 7
        out.append(n)
    return bytes(out)


def signed(*numbers):
    return unsigned(*(n * 2 if n >= 0 else -n * 2 - 1 for n in numbers))


stretch, forms = bytearray(), 0
for axis, coverage, constructions in (
        (0, variants.VertGlyphCoverage, variants.VertGlyphConstruction),
        (1, variants.HorizGlyphCoverage, variants.HorizGlyphConstruction)):
    table = dict(zip(coverage.glyphs, constructions))
    for character in characters:
        if not (construction := table.get(cmap[character])):
            continue
        larger = construction.MathGlyphVariantRecord
        parts = construction.GlyphAssembly.PartRecords if construction.GlyphAssembly else []
        stretch += unsigned(character, axis, len(larger), len(parts))
        for form in larger:
            stretch += unsigned(add(form.VariantGlyph), form.AdvanceMeasurement)
        for part in parts:
            stretch += unsigned(
                add(part.glyph), part.FullAdvance, part.StartConnectorLength,
                part.EndConnectorLength, part.PartFlags & 1,
            )
        forms += 1

metrics, steps, points = bytearray(), bytearray(), bytearray()
for name in names:
    pen = DecomposingRecordingPen(outlines)
    outlines[name].draw(pen)
    bounds = BoundsPen(outlines)
    pen.replay(bounds)
    left, bottom, right, top = bounds.bounds or (0, 0, 0, 0)
    path = [(STEPS[step], values) for step, values in pen.value if step != "closePath"]
    advance = advances[name][0]
    metrics += (
        unsigned(advance)
        + signed(italics.get(name, 0), attach.get(name, advance // 2),
                 round(left), round(right), round(bottom), round(top))
        + unsigned(len(path))
    )
    x = y = 0
    for step, values_ in path:
        ends = [(round(a), round(b)) for a, b in values_]
        if step == 1 and ends[0][0] == x:
            step = 3
        elif step == 1 and ends[0][1] == y:
            step = 4
        steps.append(step)
        for a, b in ends:
            points += signed(b - y) if step == 3 else signed(a - x) if step == 4 else signed(a - x, b - y)
            x, y = a, b

mapping, last = bytearray(), 0
for character in characters:
    mapping += unsigned(character - last, index[cmap[character]])
    last = character
output = unsigned(len(names), len(characters), forms) + metrics + steps + points + mapping + stretch
packed = zlib.compress(output, 9)
(root / "assets/fonts/STIXTwoMath.z").write_bytes(packed)
print(f"{len(names)} glyphs, {len(output)} bytes, {len(packed)} compressed")
