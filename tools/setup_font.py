"""Makes the fonts of the installer, setup/*.ttf, from Vazirmatn: python tools/setup_font.py (needs fonttools).
NSIS sizes its windows by the height of a line, and the lines of Vazirmatn are 1.7 times its size: these are 1.22, like Tahoma."""
from pathlib import Path

from fontTools import subset

ROOT = Path(__file__).parent.parent
for style in ("Regular", "Bold"):
    options = subset.Options(name_IDs="*", hinting=False)
    font = subset.load_font(ROOT / f"assets/fonts/Vazirmatn-{style}.ttf", options)
    small = subset.Subsetter(options)
    small.populate(unicodes=[*range(0x20, 0x100), *range(0x600, 0x700), *range(0x2000, 0x2070)])
    small.subset(font)
    size, os2, hhea = font["head"].unitsPerEm, font["OS/2"], font["hhea"]
    os2.usWinAscent = os2.sTypoAscender = hhea.ascent = round(.86 * size)
    os2.usWinDescent = round(.36 * size)
    os2.sTypoDescender = hhea.descent = -os2.usWinDescent
    os2.sTypoLineGap = hhea.lineGap = 0
    for record in font["name"].names:  # another name, so an installed Vazirmatn is not taken for it
        record.string = record.toUnicode().replace("Vazirmatn", "FarsiYarSetup")
    font.save(ROOT / f"setup/{style.lower()}.ttf")
