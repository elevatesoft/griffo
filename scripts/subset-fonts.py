"""Rebuilds the fonts in assets/fonts. Needs fontTools 4.60 and the upstream font.

    python3 scripts/subset-fonts.py JetBrainsMono-Regular.ttf

https://github.com/JetBrains/JetBrainsMono/blob/v2.304/fonts/ttf/JetBrainsMono-Regular.ttf
"""
import hashlib
import io
import sys
import zlib
from pathlib import Path

from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont

SOURCE = "a0bf60ef0f83c5ed4d7a75d45838548b1f6873372dfac88f71804491898d138f"
RANGES = [(0x20, 0x7E), (0xA0, 0x17F), (0x370, 0x3FF), (0x400, 0x45F), (0x2010, 0x2026),
          (0x2190, 0x2199), (0x2500, 0x259F)]
CHARACTERS = "‰€™∞≈≠≤≥✓✗\ufffd"

data = Path(sys.argv[1]).read_bytes()
if hashlib.sha256(data).hexdigest() != SOURCE:
    sys.exit("This is not JetBrains Mono Regular 2.304")
options = Options()
options.hinting = False
options.glyph_names = False
options.notdef_outline = True
options.layout_features = ["calt", "ccmp", "locl", "mark"]
options.name_IDs = [0, 1, 2, 4, 6, 13, 14]
options.drop_tables += ["DSIG"]
font = TTFont(io.BytesIO(data), recalcTimestamp=False)
subsetter = Subsetter(options)
subsetter.populate(unicodes=[c for a, b in RANGES for c in range(a, b + 1)] + [ord(c) for c in CHARACTERS])
subsetter.subset(font)
output = io.BytesIO()
font.save(output)
packed = zlib.compress(output.getvalue(), 9)
Path(__file__).parent.parent.joinpath("assets/fonts/JetBrainsMono.ttf.z").write_bytes(packed)
print(f"{len(output.getvalue())} bytes, {len(packed)} compressed")
