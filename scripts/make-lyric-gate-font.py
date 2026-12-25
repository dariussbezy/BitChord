#!/usr/bin/env python3
"""Makes AppleApp/Resources/Fonts/LyricGate-Regular.ttf (needs fontTools).

Every digit is a full square and every other sign is empty, all of them one em
wide. The lyric Live Activity masks each coming line with a timer in this font,
which shows the line from its own moment on; see LyricGate in
AppleApp/Sources/Widget/LyricLiveActivity.swift.
"""
from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen

EM = 1000
OUT = Path(__file__).resolve().parent.parent / "AppleApp/Resources/Fonts/LyricGate-Regular.ttf"


def glyph(solid):
    pen = TTGlyphPen(None)
    if solid:
        pen.moveTo((0, 0))
        for corner in ((0, EM), (EM, EM), (EM, 0)):
            pen.lineTo(corner)
        pen.closePath()
    return pen.glyph()


font = FontBuilder(EM, isTTF=True)
font.setupGlyphOrder([".notdef", "solid", "empty"])
cmap = {ord(sign): "solid" for sign in "0123456789"}
cmap |= {ord(sign): "empty" for sign in ":.,- \u2212\u2013\u00a0\u2009\u202f\u2026"}
font.setupCharacterMap(cmap)
font.setupGlyf({".notdef": glyph(False), "solid": glyph(True), "empty": glyph(False)})
font.setupHorizontalMetrics({name: (EM, 0) for name in (".notdef", "solid", "empty")})
font.setupHorizontalHeader(ascent=EM, descent=0, lineGap=0)
font.setupNameTable({
    "familyName": "LyricGate", "styleName": "Regular", "uniqueFontIdentifier": "LyricGate-Regular",
    "fullName": "LyricGate Regular", "psName": "LyricGate-Regular", "version": "Version 1.0",
})
font.setupOS2(sTypoAscender=EM, sTypoDescender=0, sTypoLineGap=0, usWinAscent=EM, usWinDescent=0)
font.setupPost()
font.updateHead(created=0, modified=0)
OUT.parent.mkdir(parents=True, exist_ok=True)
font.save(OUT)
print(OUT, OUT.stat().st_size, "bytes")
