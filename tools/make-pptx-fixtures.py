#!/usr/bin/env python3
"""Builds the evj-pptx test decks (crates/evj-pptx/tests/fixtures/*.pptx).

Needs python-pptx (and its Pillow) in a venv OUTSIDE the repo, e.g.
    python3 -m venv ~/.cache/evj-pptx-work/venv && ~/.cache/evj-pptx-work/venv/bin/pip install python-pptx
    ~/.cache/evj-pptx-work/venv/bin/python tools/make-pptx-fixtures.py [out_dir]

python-pptx cannot write animations, transitions, SVG/EMF/WMF pictures, embedded fonts or SmartArt
drawings, so those are added as hand-written XML / raw parts that mirror what PowerPoint saves.
"""
import copy
import io
import os
import struct
import subprocess
import sys
import tempfile

from lxml import etree
from PIL import Image, ImageDraw
from pptx import Presentation
from pptx.dml.color import RGBColor
from pptx.enum.dml import MSO_PATTERN_TYPE
from pptx.enum.shapes import MSO_CONNECTOR, MSO_SHAPE
from pptx.enum.text import MSO_ANCHOR, MSO_AUTO_SIZE, PP_ALIGN
from pptx.opc.constants import RELATIONSHIP_TYPE as RT
from pptx.opc.package import Part
from pptx.opc.packuri import PackURI
from pptx.oxml.ns import qn
from pptx.util import Emu, Inches, Pt

OUT = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(__file__), "..", "crates", "evj-pptx", "tests", "fixtures")
FONTS = os.path.join(os.path.dirname(__file__), "..", "assets", "fonts")
NS = {
    "a": "http://schemas.openxmlformats.org/drawingml/2006/main",
    "p": "http://schemas.openxmlformats.org/presentationml/2006/main",
    "r": "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
}
NSDECL = 'xmlns:a="%s" xmlns:p="%s" xmlns:r="%s"' % (NS["a"], NS["p"], NS["r"])
W16 = 12192000


def frag(xml):
    """Parses an XML fragment written with a:/p:/r: prefixes."""
    return etree.fromstring('<root %s>%s</root>' % (NSDECL, xml))[0]


def widen(prs):
    """python-pptx's template is 4:3; stretch masters/layouts horizontally to 16:9."""
    k = W16 / prs.slide_width
    prs.slide_width = W16
    parts = [prs.slide_master] + list(prs.slide_layouts)
    for part in parts:
        for el in part.shapes._spTree.iter(qn("a:off"), qn("a:ext")):
            for attr in ("x", "cx"):
                if el.get(attr) is not None:
                    el.set(attr, str(int(int(el.get(attr)) * k)))


def new_deck():
    prs = Presentation()
    widen(prs)
    return prs


def blank(prs):
    return prs.slides.add_slide(prs.slide_layouts[6])


def notes(slide, text):
    slide.notes_slide.notes_text_frame.text = text


def textbox(slide, x, y, w, h, text, size=18, **kw):
    tb = slide.shapes.add_textbox(Inches(x), Inches(y), Inches(w), Inches(h))
    tf = tb.text_frame
    tf.word_wrap = kw.get("wrap", True)
    tf.text = text
    for p in tf.paragraphs:
        for r in p.runs:
            r.font.size = Pt(size)
            if "font" in kw:
                r.font.name = kw["font"]
    if "align" in kw:
        for p in tf.paragraphs:
            p.alignment = kw["align"]
    if "anchor" in kw:
        tf.vertical_anchor = kw["anchor"]
    if kw.get("border"):
        tb.line.color.rgb = RGBColor(0x80, 0x80, 0x80)
        tb.line.width = Pt(0.75)
    return tb


# ---------------------------------------------------------------- text deck
def make_text():
    prs = new_deck()
    s = prs.slides.add_slide(prs.slide_layouts[0])
    s.shapes.title.text = "EVJ PPTX Engine"
    s.placeholders[1].text = "Rendering test — Selamat datang di acara kami!"
    notes(s, "Catatan pembicara untuk slide pertama.\nBaris kedua.")

    s = prs.slides.add_slide(prs.slide_layouts[1])
    s.shapes.title.text = "Bullets and levels"
    body = s.placeholders[1].text_frame
    body.text = "First level bullet with enough words to wrap onto a second line inside the placeholder"
    for lvl, t in [(1, "Second level"), (2, "Third level"), (1, "Back to second"), (0, "First level again")]:
        p = body.add_paragraph()
        p.text = t
        p.level = lvl
    notes(s, "Bullets: levels 0-2.")

    s = blank(prs)
    tb = slide_shapes = s.shapes.add_textbox(Inches(0.5), Inches(0.3), Inches(6), Inches(1.5))
    tf = tb.text_frame
    tf.word_wrap = True
    p = tf.paragraphs[0]
    for text, f in [("Bold ", dict(bold=True)), ("italic ", dict(italic=True)), ("underline ", dict(underline=True)), ("red ", dict(color=(0xC0, 0, 0))), ("big ", dict(size=32)), ("small", dict(size=10))]:
        r = p.add_run()
        r.text = text
        r.font.size = Pt(f.get("size", 20))
        r.font.bold = f.get("bold")
        r.font.italic = f.get("italic")
        r.font.underline = f.get("underline")
        if "color" in f:
            r.font.color.rgb = RGBColor(*f["color"])
    for i, (al, name) in enumerate([(PP_ALIGN.LEFT, "Left"), (PP_ALIGN.CENTER, "Center"), (PP_ALIGN.RIGHT, "Right"), (PP_ALIGN.JUSTIFY, "Justify")]):
        textbox(s, 0.5 + i * 3.1, 2.0, 2.9, 2.0, name + ": the quick brown fox jumps over the lazy dog again and again", 14, align=al, border=True)
    for i, (an, name) in enumerate([(MSO_ANCHOR.TOP, "Top"), (MSO_ANCHOR.MIDDLE, "Middle"), (MSO_ANCHOR.BOTTOM, "Bottom")]):
        textbox(s, 0.5 + i * 3.1, 4.3, 2.9, 1.4, name, 16, anchor=an, border=True)
    textbox(s, 9.8, 4.3, 3.0, 0.5, "No wrap: this line keeps going past the box edge", 14, wrap=False, border=True)
    textbox(s, 0.5, 6.0, 12.3, 1.0, "Line breaking: Supercalifragilisticexpialidocious-is-a-very-long-word-without-spaces-that-must-break-somewhere-inside-the-box", 16, border=True)
    notes(s, "Run formatting, alignment, anchoring, wrapping.")

    # Autofit + spacing.
    s = prs.slides.add_slide(prs.slide_layouts[1])
    s.shapes.title.text = "Autofit and spacing"
    body = s.placeholders[1].text_frame
    body.text = "This body is shrunk by normAutofit (fontScale 62.5%, line spacing −20%)."
    for i in range(9):
        body.add_paragraph().text = "Paragraph %d of an overflowing body placeholder" % (i + 2)
    bp = body._txBody.find(qn("a:bodyPr"))
    for c in list(bp):
        bp.remove(c)
    bp.append(frag('<a:normAutofit fontScale="62500" lnSpcReduction="20000"/>'))
    for i, (spc, label) in enumerate([("<a:spcPct val=\"80000\"/>", "80%"), ("<a:spcPct val=\"150000\"/>", "150%"), ("<a:spcPts val=\"3000\"/>", "exactly 30pt")]):
        tb = textbox(s, 7.0, 1.6 + i * 1.8, 5.8, 1.7, "Line spacing %s: first line, then wrapped text continues here on the next line." % label, 16, border=True)
        pPr = tb.text_frame.paragraphs[0]._p.get_or_add_pPr()
        pPr.insert(0, frag("<a:lnSpc>%s</a:lnSpc>" % spc))
    tb = textbox(s, 0.5, 6.3, 6.0, 1.0, "Space before 12pt", 14, border=True)
    p2 = tb.text_frame.add_paragraph()
    p2.text = "Second paragraph after 12pt space before"
    p2.space_before = Pt(12)
    for r in p2.runs:
        r.font.size = Pt(14)

    # Numbering, bullets, run effects.
    s = blank(prs)
    tb = textbox(s, 0.5, 0.4, 6.0, 4.0, "", 18, border=True)
    tf = tb.text_frame
    items = [("arabicPeriod", "One"), ("arabicPeriod", "Two"), ("arabicPeriod", "Three"), ("romanUcPeriod", "Roman one"), ("romanUcPeriod", "Roman two"), ("alphaLcParenR", "Alpha a"), ("alphaLcParenR", "Alpha b")]
    for i, (kind, text) in enumerate(items):
        p = tf.paragraphs[0] if i == 0 else tf.add_paragraph()
        p.text = text
        for r in p.runs:
            r.font.size = Pt(18)
        pPr = p._p.get_or_add_pPr()
        pPr.set("marL", "457200")
        pPr.set("indent", "-457200")
        pPr.append(frag('<a:buFont typeface="+mj-lt"/>'))
        pPr.append(frag('<a:buAutoNum type="%s"/>' % kind))
    tb = textbox(s, 6.8, 0.4, 6.0, 3.0, "", 18, border=True)
    tf = tb.text_frame
    for i, (font, ch, color, text) in enumerate([("Arial", "•", "C00000", "Arial bullet, red"), ("Wingdings", "§", "0070C0", "Wingdings square"), ("Wingdings", "Ø", "00B050", "Wingdings arrow"), ("Wingdings", "ü", "7030A0", "Wingdings check")]):
        p = tf.paragraphs[0] if i == 0 else tf.add_paragraph()
        p.text = text
        for r in p.runs:
            r.font.size = Pt(18)
        pPr = p._p.get_or_add_pPr()
        pPr.set("marL", "342900")
        pPr.set("indent", "-342900")
        pPr.append(frag('<a:buClr><a:srgbClr val="%s"/></a:buClr>' % color))
        pPr.append(frag('<a:buSzPct val="120000"/>'))
        pPr.append(frag('<a:buFont typeface="%s" pitchFamily="2" charset="2"/>' % font))
        pPr.append(frag('<a:buChar char="%s"/>' % ch))
    tb = textbox(s, 0.5, 4.7, 12.3, 2.5, "", 20, border=True)
    p = tb.text_frame.paragraphs[0]
    for text, attrs, extra in [
        ("E=mc", "", ""), ("2", ' baseline="30000"', ""), ("  H", "", ""), ("2", ' baseline="-25000"', ""), ("O  ", "", ""),
        ("SPACED ", ' spc="600"', ""), ("all caps ", ' cap="all"', ""), ("Small Caps ", ' cap="small"', ""),
        ("struck ", ' strike="sngStrike"', ""), ("highlight", "", '<a:highlight><a:srgbClr val="FFFF00"/></a:highlight>'),
    ]:
        r = frag('<a:r><a:rPr lang="en-US" sz="2400"%s>%s</a:rPr><a:t>%s</a:t></a:r>' % (attrs, extra, text))
        p._p.append(r)
    notes(s, "Numbering, bullet fonts, run effects.")

    # Vertical / rotated text, text in shapes, gradient text.
    s = blank(prs)
    tb = textbox(s, 0.5, 0.5, 1.2, 5.5, "Vertical text box", 24, border=True)
    tb.text_frame._txBody.find(qn("a:bodyPr")).set("vert", "vert")
    tb = textbox(s, 2.0, 0.5, 1.2, 5.5, "Vertical 270", 24, border=True)
    tb.text_frame._txBody.find(qn("a:bodyPr")).set("vert", "vert270")
    tb = textbox(s, 4.0, 1.0, 4.0, 1.0, "Rotated 20 degrees", 24, border=True)
    tb.rotation = 20
    e = s.shapes.add_shape(MSO_SHAPE.OVAL, Inches(8.8), Inches(0.5), Inches(4), Inches(2.5))
    e.text_frame.text = "Text inside an ellipse wraps inside the inscribed rectangle"
    rr = s.shapes.add_shape(MSO_SHAPE.ROUNDED_RECTANGLE, Inches(8.8), Inches(3.4), Inches(4), Inches(1.5))
    rr.text_frame.text = "Rounded rectangle"
    tb = textbox(s, 3.5, 4.0, 5.0, 1.5, "", 54)
    p = tb.text_frame.paragraphs[0]
    p._p.append(frag('<a:r><a:rPr lang="en-US" sz="5400" b="1"><a:gradFill><a:gsLst><a:gs pos="0"><a:srgbClr val="FF0000"/></a:gs><a:gs pos="100000"><a:srgbClr val="0000FF"/></a:gs></a:gsLst><a:lin ang="0" scaled="1"/></a:gradFill></a:rPr><a:t>Gradient</a:t></a:r>'))
    tb = textbox(s, 3.5, 5.7, 6.0, 1.0, "", 40)
    p = tb.text_frame.paragraphs[0]
    p._p.append(frag('<a:r><a:rPr lang="en-US" sz="4000" b="1"><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill><a:ln w="19050"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:ln></a:rPr><a:t>Outlined text</a:t></a:r>'))

    # Fonts and fallback.
    s = blank(prs)
    for i, font in enumerate(["Calibri", "Calibri Light", "Cambria", "Arial", "Times New Roman", "Courier New", "Foo Sans Unknown"]):
        textbox(s, 0.5, 0.3 + i * 0.75, 12.0, 0.7, "%s — The quick brown fox jumps over the lazy dog 0123456789" % font, 22, font=font)
    textbox(s, 0.5, 5.6, 12.0, 0.7, "Unicode: Ñandú çà été — Ελληνικά — Кириллица", 22)
    textbox(s, 0.5, 6.4, 12.0, 0.7, "CJK 日本語のテキスト — Arabic مرحبا بالعالم", 22)
    notes(s, "Font substitution and fallback.")
    prs.save(os.path.join(OUT, "text.pptx"))


# ---------------------------------------------------------------- shapes deck
def make_shapes():
    prs = new_deck()
    s = blank(prs)
    kinds = [MSO_SHAPE.RECTANGLE, MSO_SHAPE.ROUNDED_RECTANGLE, MSO_SHAPE.OVAL, MSO_SHAPE.ISOSCELES_TRIANGLE, MSO_SHAPE.RIGHT_TRIANGLE, MSO_SHAPE.PARALLELOGRAM,
             MSO_SHAPE.TRAPEZOID, MSO_SHAPE.DIAMOND, MSO_SHAPE.PENTAGON, MSO_SHAPE.HEXAGON, MSO_SHAPE.OCTAGON, MSO_SHAPE.STAR_5_POINT,
             MSO_SHAPE.STAR_12_POINT, MSO_SHAPE.RIGHT_ARROW, MSO_SHAPE.LEFT_RIGHT_ARROW, MSO_SHAPE.UP_ARROW, MSO_SHAPE.CHEVRON, MSO_SHAPE.HEART,
             MSO_SHAPE.LIGHTNING_BOLT, MSO_SHAPE.SUN, MSO_SHAPE.MOON, MSO_SHAPE.CLOUD, MSO_SHAPE.DONUT, MSO_SHAPE.BLOCK_ARC,
             MSO_SHAPE.CAN, MSO_SHAPE.CUBE, MSO_SHAPE.FLOWCHART_DOCUMENT, MSO_SHAPE.RECTANGULAR_CALLOUT, MSO_SHAPE.CLOUD_CALLOUT, MSO_SHAPE.PIE,
             MSO_SHAPE.ARC, MSO_SHAPE.FRAME, MSO_SHAPE.PLAQUE, MSO_SHAPE.SMILEY_FACE, MSO_SHAPE.NO_SYMBOL, MSO_SHAPE.WAVE]
    for i, k in enumerate(kinds):
        x, y = 0.3 + (i % 9) * 1.45, 0.3 + (i // 9) * 1.75
        s.shapes.add_shape(k, Inches(x), Inches(y), Inches(1.25), Inches(1.25))
    notes(s, "36 preset shapes with the theme's default style.")

    s = blank(prs)
    sh = s.shapes.add_shape(MSO_SHAPE.RECTANGLE, Inches(0.4), Inches(0.4), Inches(2.8), Inches(2))
    sh.fill.solid()
    sh.fill.fore_color.rgb = RGBColor(0x2E, 0x8B, 0x57)
    sh.line.fill.background()
    sh = s.shapes.add_shape(MSO_SHAPE.RECTANGLE, Inches(1.4), Inches(1.4), Inches(2.8), Inches(2))
    sh.fill.solid()
    sh.fill.fore_color.rgb = RGBColor(0xFF, 0x80, 0x00)
    sh.fill._xPr.find(qn("a:solidFill"))[0].append(frag('<a:alpha val="50000"/>'))
    for i, ang in enumerate([0, 45, 90]):
        sh = s.shapes.add_shape(MSO_SHAPE.RECTANGLE, Inches(4.6 + i * 2.8), Inches(0.4), Inches(2.5), Inches(2))
        sh.fill.gradient()
        sh.fill.gradient_angle = ang
        stops = sh.fill.gradient_stops
        stops[0].color.rgb = RGBColor(0xFF, 0xFF, 0x00)
        stops[1].color.rgb = RGBColor(0x80, 0x00, 0x80)
    sh = s.shapes.add_shape(MSO_SHAPE.OVAL, Inches(0.4), Inches(4.0), Inches(3), Inches(3))
    spPr = sh._element.spPr
    spPr.insert(2, frag('<a:gradFill rotWithShape="1"><a:gsLst><a:gs pos="0"><a:srgbClr val="FFFFFF"/></a:gs><a:gs pos="100000"><a:srgbClr val="1F4E79"/></a:gs></a:gsLst><a:path path="circle"><a:fillToRect l="50000" t="50000" r="50000" b="50000"/></a:path></a:gradFill>'))
    sh = s.shapes.add_shape(MSO_SHAPE.RECTANGLE, Inches(3.8), Inches(4.0), Inches(2.5), Inches(2.5))
    sh.fill.patterned()
    sh.fill.pattern = MSO_PATTERN_TYPE.WIDE_UPWARD_DIAGONAL
    sh.fill.fore_color.rgb = RGBColor(0, 0, 0x80)
    sh.fill.back_color.rgb = RGBColor(0xDD, 0xEE, 0xFF)
    sh = s.shapes.add_shape(MSO_SHAPE.RECTANGLE, Inches(6.7), Inches(4.0), Inches(2.5), Inches(2.5))
    sh.fill.background()
    sh.line.color.rgb = RGBColor(0xC0, 0, 0)
    sh.line.width = Pt(6)
    sh.line.dash_style = 4  # dash
    sh = s.shapes.add_shape(MSO_SHAPE.ROUNDED_RECTANGLE, Inches(9.6), Inches(4.0), Inches(3.2), Inches(2.5))
    sh.shadow.inherit = False
    spPr = sh._element.spPr
    spPr.append(frag('<a:effectLst><a:outerShdw blurRad="152400" dist="101600" dir="2700000" algn="tl" rotWithShape="0"><a:prstClr val="black"><a:alpha val="50000"/></a:prstClr></a:outerShdw></a:effectLst>'))
    sh.text_frame.text = "Drop shadow"
    notes(s, "Fills: solid, alpha, gradients, radial, pattern, dashed line, shadow.")

    s = blank(prs)
    heads = ["triangle", "stealth", "arrow", "oval", "diamond"]
    for i, hd in enumerate(heads):
        c = s.shapes.add_connector(MSO_CONNECTOR.STRAIGHT, Inches(0.5), Inches(0.5 + i * 0.6), Inches(5.0), Inches(0.5 + i * 0.6))
        c.line.width = Pt(3)
        c.line.color.rgb = RGBColor(0x20, 0x20, 0x20)
        ln = c.line._get_or_add_ln()
        ln.append(frag('<a:headEnd type="%s"/>' % hd))
        ln.append(frag('<a:tailEnd type="%s" w="lg" len="lg"/>' % hd))
    for i, dash in enumerate(["sysDot", "sysDash", "dash", "dashDot", "lgDash", "lgDashDotDot"]):
        c = s.shapes.add_connector(MSO_CONNECTOR.STRAIGHT, Inches(6.5), Inches(0.5 + i * 0.5), Inches(12.5), Inches(0.5 + i * 0.5))
        c.line.width = Pt(4)
        ln = c.line._get_or_add_ln()
        ln.append(frag('<a:prstDash val="%s"/>' % dash))
    c = s.shapes.add_connector(MSO_CONNECTOR.ELBOW, Inches(0.5), Inches(4.0), Inches(4.5), Inches(6.5))
    c.line.width = Pt(2)
    c.line._get_or_add_ln().append(frag('<a:tailEnd type="triangle"/>'))
    c = s.shapes.add_connector(MSO_CONNECTOR.CURVE, Inches(5.0), Inches(4.0), Inches(9.0), Inches(6.5))
    c.line.width = Pt(2)
    for i, cap in enumerate(["flat", "rnd", "sq"]):
        c = s.shapes.add_connector(MSO_CONNECTOR.STRAIGHT, Inches(9.5), Inches(4.2 + i * 0.8), Inches(12.5), Inches(4.2 + i * 0.8))
        c.line.width = Pt(14)
        c.line._get_or_add_ln().set("cap", cap)
    notes(s, "Arrowheads, dashes, connectors, caps.")

    s = blank(prs)
    for i, rot in enumerate([0, 30, 90, 180]):
        a = s.shapes.add_shape(MSO_SHAPE.RIGHT_ARROW, Inches(0.5 + i * 2.2), Inches(0.5), Inches(1.8), Inches(1.0))
        a.rotation = rot
    for i, (fh, fv) in enumerate([(0, 0), (1, 0), (0, 1), (1, 1)]):
        t = s.shapes.add_shape(MSO_SHAPE.RIGHT_TRIANGLE, Inches(0.5 + i * 2.2), Inches(2.2), Inches(1.6), Inches(1.4))
        xfrm = t._element.spPr.find(qn("a:xfrm"))
        if fh:
            xfrm.set("flipH", "1")
        if fv:
            xfrm.set("flipV", "1")
    g = s.shapes.add_group_shape()
    r1 = g.shapes.add_shape(MSO_SHAPE.RECTANGLE, Inches(9.0), Inches(0.5), Inches(1.5), Inches(1.5))
    r2 = g.shapes.add_shape(MSO_SHAPE.OVAL, Inches(10.5), Inches(1.5), Inches(1.5), Inches(1.5))
    r2.fill.solid()
    r2.fill.fore_color.rgb = RGBColor(0xC0, 0x00, 0x00)
    g.rotation = 15
    ff = s.shapes.build_freeform(1.0, 4.5, scale=Inches(1))
    ff.add_line_segments([(3.0, 4.5), (3.5, 6.0), (2.0, 7.0), (0.5, 6.0)], close=True)
    ff.convert_to_shape()
    rr = s.shapes.add_shape(MSO_SHAPE.ROUNDED_RECTANGLE, Inches(5.0), Inches(4.5), Inches(3), Inches(2))
    rr.adjustments[0] = 0.4
    st = s.shapes.add_shape(MSO_SHAPE.STAR_5_POINT, Inches(9.0), Inches(4.2), Inches(3), Inches(3))
    st.rotation = 200
    st.text_frame.text = "Rotated star text"
    notes(s, "Rotation, flips, groups, freeform, adjustments.")

    s = blank(prs)
    bg = s.background.fill
    bg.gradient()
    bg.gradient_angle = 90
    bg.gradient_stops[0].color.rgb = RGBColor(0x0B, 0x1F, 0x3A)
    bg.gradient_stops[1].color.rgb = RGBColor(0x3A, 0x6E, 0xA5)
    textbox(s, 1, 3, 11, 1.5, "Slide with a gradient background", 40)
    for p in s.shapes[-1].text_frame.paragraphs:
        for r in p.runs:
            r.font.color.rgb = RGBColor(0xFF, 0xFF, 0xFF)
    prs.save(os.path.join(OUT, "shapes.pptx"))


# ---------------------------------------------------------------- tables
def make_tables():
    prs = new_deck()
    s = prs.slides.add_slide(prs.slide_layouts[5])
    s.shapes.title.text = "Default table style"
    rows, cols = 5, 4
    t = s.shapes.add_table(rows, cols, Inches(0.8), Inches(1.8), Inches(11.5), Inches(3.5)).table
    for r in range(rows):
        for c in range(cols):
            t.cell(r, c).text = "Header %d" % (c + 1) if r == 0 else "Row %d col %d" % (r, c + 1)
    t.cell(2, 1).text = "A longer cell text that wraps to grow the row height"
    s = prs.slides.add_slide(prs.slide_layouts[5])
    s.shapes.title.text = "Merged cells and custom fills"
    gt = s.shapes.add_table(4, 4, Inches(0.8), Inches(1.8), Inches(11.5), Inches(4)).table
    gt.first_row = False
    gt.horz_banding = False
    for r in range(4):
        for c in range(4):
            gt.cell(r, c).text = "%d,%d" % (r, c)
    gt.cell(0, 0).merge(gt.cell(0, 1))
    gt.cell(0, 0).text = "Merged across"
    gt.cell(1, 3).merge(gt.cell(3, 3))
    gt.cell(1, 3).text = "Merged down"
    cell = gt.cell(2, 1)
    cell.fill.solid()
    cell.fill.fore_color.rgb = RGBColor(0xFF, 0xC0, 0x00)
    cell.vertical_anchor = MSO_ANCHOR.MIDDLE
    cell.text_frame.paragraphs[0].alignment = PP_ALIGN.CENTER
    tcPr = gt.cell(3, 0)._tc.get_or_add_tcPr()
    for side in ("lnL", "lnR", "lnT", "lnB"):
        tcPr.append(frag('<a:%s w="38100"><a:solidFill><a:srgbClr val="C00000"/></a:solidFill></a:%s>' % (side, side)))
    prs.save(os.path.join(OUT, "tables.pptx"))


# ---------------------------------------------------------------- pictures
def png_bytes(img, fmt="PNG", **kw):
    b = io.BytesIO()
    img.save(b, fmt, **kw)
    return b.getvalue()


def test_image(w, h, alpha=False):
    img = Image.new("RGBA" if alpha else "RGB", (w, h), (0, 0, 0, 0) if alpha else (255, 255, 255))
    d = ImageDraw.Draw(img)
    for i in range(8):
        d.rectangle([i * w // 8, 0, (i + 1) * w // 8, h // 2], fill=[(255, 0, 0), (0, 160, 0), (0, 0, 255), (255, 200, 0), (0, 200, 200), (200, 0, 200), (40, 40, 40), (200, 200, 200)][i] + ((255,) if alpha else ()))
    d.ellipse([w // 4, h // 3, 3 * w // 4, h - 4], fill=(30, 90, 200, 200) if alpha else (30, 90, 200), outline=(0, 0, 0))
    return img


class RawPart(Part):
    pass


def add_part(slide, partname, content_type, blob, reltype):
    pkg = slide.part.package
    part = RawPart(PackURI(partname), content_type, pkg, blob)
    return slide.part.relate_to(part, reltype)


def raw_picture(slide, rid, x, y, w, h, name, extra_blip="", geom="rect"):
    sid = max([int(e.get("id")) for e in slide.shapes._spTree.iter(qn("p:cNvPr"))] + [1]) + 1
    pic = frag(
        '<p:pic><p:nvPicPr><p:cNvPr id="%d" name="%s"/><p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr>'
        '<p:blipFill><a:blip r:embed="%s">%s</a:blip><a:stretch><a:fillRect/></a:stretch></p:blipFill>'
        '<p:spPr><a:xfrm><a:off x="%d" y="%d"/><a:ext cx="%d" cy="%d"/></a:xfrm><a:prstGeom prst="%s"><a:avLst/></a:prstGeom></p:spPr></p:pic>'
        % (sid, name, rid, extra_blip, Inches(x), Inches(y), Inches(w), Inches(h), geom))
    slide.shapes._spTree.append(pic)
    return pic


def emf_bytes():
    """A small EMF: brush/pen objects, rectangle, ellipse, polygon, polyline, text, and an EMF+ comment."""
    recs = []

    def rec(t, payload):
        recs.append(struct.pack("<II", t, 8 + len(payload)) + payload)

    def rectl(l, t, r, b):
        return struct.pack("<iiii", l, t, r, b)
    # objects
    rec(39, struct.pack("<IIII", 1, 0, 0x00C08040, 0))   # CREATEBRUSHINDIRECT ih=1 solid colorref 0x00BBGGRR
    rec(38, struct.pack("<IIiiI", 2, 0, 40, 0, 0x00000080))  # CREATEPEN ih=2 solid width 40 color
    rec(37, struct.pack("<I", 1))  # SELECTOBJECT brush
    rec(37, struct.pack("<I", 2))  # SELECTOBJECT pen
    rec(43, rectl(100, 100, 900, 500))  # RECTANGLE
    rec(39, struct.pack("<IIII", 3, 0, 0x0000C0FF, 0))
    rec(37, struct.pack("<I", 3))
    rec(42, rectl(1000, 100, 1900, 900))  # ELLIPSE
    pts = [(200, 700), (500, 1200), (800, 700)]
    rec(86, rectl(200, 700, 800, 1200) + struct.pack("<I", len(pts)) + b"".join(struct.pack("<hh", *p) for p in pts))  # POLYGON16
    pl = [(100, 1500), (600, 1300), (1100, 1500), (1600, 1300)]
    rec(87, rectl(100, 1300, 1600, 1500) + struct.pack("<I", len(pl)) + b"".join(struct.pack("<hh", *p) for p in pl))  # POLYLINE16
    # EMF+ comment (dual EMF): signature "EMF+" then an EMF+ header record; renderers use the EMF part.
    emfplus = b"EMF+" + struct.pack("<HHII", 0x4001, 1, 28, 16) + struct.pack("<IIII", 0xDBC01002, 1, 96, 96)
    rec(70, struct.pack("<I", len(emfplus)) + emfplus)
    # font + text
    face = "Arial".encode("utf-16-le").ljust(64, b"\0")
    logfont = struct.pack("<iiiiiBBBBBBBB", -160, 0, 0, 0, 700, 0, 0, 0, 0, 0, 0, 0, 0) + face
    rec(82, struct.pack("<I", 4) + logfont)  # EXTCREATEFONTINDIRECTW ih=4
    rec(37, struct.pack("<I", 4))
    rec(24, struct.pack("<I", 0x00402000))  # SETTEXTCOLOR
    rec(18, struct.pack("<I", 1))  # SETBKMODE transparent
    text = "EMF text".encode("utf-16-le")
    nchars = len(text) // 2
    off_string = 8 + 16 + 4 + 4 + 4 + 8 + 4 + 4 + 4 + 16 + 4  # record header … offDx
    emrtext = struct.pack("<iiIII", 1000, 1400, nchars, off_string, 0) + rectl(0, 0, 0, 0) + struct.pack("<I", 0)
    payload = rectl(0, 0, 0, 0) + struct.pack("<Iff", 1, 1.0, 1.0) + emrtext + text
    rec(84, payload)  # EXTTEXTOUTW
    rec(14, struct.pack("<III", 0, 16, 20))  # EOF
    body = b"".join(recs)
    nrec = len(recs) + 1
    desc = "EVJ\0test\0\0".encode("utf-16-le")
    hdr_size = 100  # EMR_HEADER with pixel-format fields (no micrometres)
    total = hdr_size + len(desc) + len(body)
    header = struct.pack("<II", 1, hdr_size + len(desc)) + rectl(0, 0, 2000, 1800) + rectl(0, 0, 52910, 47619) + struct.pack("<IIIIHHIII", 0x464D4520, 0x10000, total, nrec, 5, 0, len(desc) // 2, hdr_size, 0) + struct.pack("<iiii", 1920, 1080, 508, 286) + struct.pack("<III", 0, 0, 0)
    header = header[:hdr_size]
    return header + desc + body


def wmf_bytes():
    """Placeable WMF: brush, pen, rectangle, ellipse, polygon, text."""
    recs = []

    def rec(fn, *words, raw=b""):
        payload = b"".join(struct.pack("<h", w) for w in words) + raw
        size = (6 + len(payload)) // 2
        recs.append(struct.pack("<IH", size, fn) + payload)
    rec(0x020B, 0, 0)  # SETWINDOWORG y x
    rec(0x020C, 1000, 2000)  # SETWINDOWEXT y x
    rec(0x02FC, raw=struct.pack("<HIh", 0, 0x0000A000, 0))  # CREATEBRUSHINDIRECT green
    rec(0x012D, 0)  # SELECTOBJECT 0
    rec(0x02FA, raw=struct.pack("<HhhI", 0, 20, 0, 0x00000000))  # CREATEPENINDIRECT black width 20
    rec(0x012D, 1)
    rec(0x041B, 500, 900, 100, 100)  # RECTANGLE bottom right top left
    rec(0x0418, 900, 1900, 100, 1000)  # ELLIPSE
    pts = [(200, 950), (600, 600), (1000, 950)]
    rec(0x0324, len(pts), raw=b"".join(struct.pack("<hh", *p) for p in pts))  # POLYGON
    rec(0x0209, raw=struct.pack("<I", 0x000000C0))  # SETTEXTCOLOR
    rec(0x0102, 1)  # SETBKMODE transparent
    lf = struct.pack("<hhhhhBBBBBBBB", -120, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 0, 0) + b"Arial\0\0\0"
    rec(0x02FB, raw=lf)  # CREATEFONTINDIRECT
    rec(0x012D, 2)
    s = b"WMF text"
    rec(0x0521, len(s), raw=s + struct.pack("<hh", 700, 1100))  # TEXTOUT: count, string, y, x
    rec(0x0000)  # EOF
    body = b"".join(recs)
    maxrec = max(len(r) for r in recs) // 2
    hdr = struct.pack("<HHHIHIH", 1, 9, 0x0300, (18 + len(body)) // 2, 3, maxrec, 0)
    place = struct.pack("<IHhhhhHI", 0x9AC6CDD7, 0, 0, 0, 2000, 1000, 1440, 0)
    chk = 0
    for i in range(0, 20, 2):
        chk ^= struct.unpack("<H", place[i:i + 2])[0]
    place += struct.pack("<H", chk)
    return place + hdr + body


SVG = b"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200" width="200" height="200">
<circle cx="100" cy="100" r="90" fill="#ffcc00" stroke="#333" stroke-width="6"/>
<circle cx="70" cy="80" r="12" fill="#333"/><circle cx="130" cy="80" r="12" fill="#333"/>
<path d="M55 125 Q100 170 145 125" fill="none" stroke="#333" stroke-width="8" stroke-linecap="round"/>
</svg>"""


def make_images():
    prs = new_deck()
    tmp = tempfile.mkdtemp()
    s = blank(prs)
    paths = {}
    img = test_image(400, 300)
    for fmt, ext in [("PNG", "png"), ("JPEG", "jpg"), ("GIF", "gif"), ("BMP", "bmp"), ("TIFF", "tiff")]:
        p = os.path.join(tmp, "img." + ext)
        (img.convert("RGB") if fmt == "JPEG" else img).save(p, fmt)
        paths[ext] = p
    alpha = os.path.join(tmp, "alpha.png")
    test_image(400, 300, alpha=True).save(alpha)
    for i, ext in enumerate(["png", "jpg", "gif", "bmp", "tiff"]):
        s.shapes.add_picture(paths[ext], Inches(0.3 + i * 2.6), Inches(0.4), Inches(2.4), Inches(1.8))
        textbox(s, 0.3 + i * 2.6, 2.25, 2.4, 0.4, ext.upper(), 14, align=PP_ALIGN.CENTER)
    s.shapes.add_picture(alpha, Inches(0.3), Inches(3.0), Inches(3.2), Inches(2.4))
    pic = s.shapes.add_picture(paths["png"], Inches(4.0), Inches(3.0), Inches(3.2), Inches(2.4))
    pic.crop_left, pic.crop_top, pic.crop_right = 0.25, 0.1, 0.25
    pic = s.shapes.add_picture(paths["jpg"], Inches(7.6), Inches(3.0), Inches(2.4), Inches(1.8))
    pic.rotation = 20
    pic._element.blipFill.find(qn("a:blip")).append(frag('<a:alphaModFix amt="50000"/>'))
    pic = s.shapes.add_picture(paths["png"], Inches(10.3), Inches(3.0), Inches(2.6), Inches(2.6))
    pic._element.spPr.find(qn("a:prstGeom")).set("prst", "ellipse")
    notes(s, "Raster formats, alpha, crop, rotation, transparency, ellipse crop.")

    s = blank(prs)
    rid_png = s.part.relate_to(s.part.package.get_or_add_image_part(io.BytesIO(png_bytes(Image.new("RGB", (200, 200), (255, 204, 0))))), RT.IMAGE)
    rid_svg = add_part(s, "/ppt/media/evj-test.svg", "image/svg+xml", SVG, RT.IMAGE)
    raw_picture(s, rid_png, 0.5, 0.5, 3, 3, "SVG picture",
                '<a:extLst><a:ext uri="{96DAC541-7B7A-43D3-8B79-37D633B846F1}"><asvg:svgBlip xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main" r:embed="%s"/></a:ext></a:extLst>' % rid_svg)
    rid_emf = add_part(s, "/ppt/media/evj-test.emf", "image/x-emf", emf_bytes(), RT.IMAGE)
    raw_picture(s, rid_emf, 4.0, 0.5, 4.4, 4.0, "EMF picture")
    rid_wmf = add_part(s, "/ppt/media/evj-test.wmf", "image/x-wmf", wmf_bytes(), RT.IMAGE)
    raw_picture(s, rid_wmf, 8.8, 0.5, 4.0, 2.0, "WMF picture")
    sh = s.shapes.add_shape(MSO_SHAPE.HEART, Inches(0.5), Inches(4.0), Inches(3), Inches(3))
    spPr = sh._element.spPr
    for f in spPr.findall(qn("a:solidFill")):
        spPr.remove(f)
    spPr.insert(2, frag('<a:blipFill><a:blip r:embed="%s"/><a:stretch><a:fillRect/></a:stretch></a:blipFill>' % s.part.relate_to(s.part.package.get_or_add_image_part(paths["jpg"]), RT.IMAGE)))
    notes(s, "SVG (svgBlip with PNG fallback), EMF, WMF, picture fill in a shape.")
    prs.save(os.path.join(OUT, "images.pptx"))


# ---------------------------------------------------------------- animations
class Timing:
    """Writes p:timing like PowerPoint: tmRoot → mainSeq → click groups → with/after groups → effects."""

    def __init__(self):
        self.id = 2
        self.clicks = []  # list of click groups; each: list of (delay_ms, [effect xml])

    def nid(self):
        self.id += 1
        return self.id

    def effect(self, spid, preset, cls, subtype, node, behaviors, delay=0, para=None, grp=0):
        tgt = '<p:spTgt spid="%d"/>' % spid if para is None else '<p:spTgt spid="%d"><p:txEl><p:pRg st="%d" end="%d"/></p:txEl></p:spTgt>' % (spid, para, para)
        inner = "".join(b(self, tgt) for b in behaviors)
        return ('<p:par><p:cTn id="%d" presetID="%d" presetClass="%s" presetSubtype="%d" fill="hold" grpId="%d" nodeType="%s">'
                '<p:stCondLst><p:cond delay="%d"/></p:stCondLst><p:childTnLst>%s</p:childTnLst></p:cTn></p:par>'
                % (self.nid(), preset, cls, subtype, grp, node, delay, inner))

    def xml(self, bld=""):
        groups = []
        for ci, click in enumerate(self.clicks):
            subs = []
            for (start, effects) in click["subs"]:
                subs.append('<p:par><p:cTn id="%d" fill="hold"><p:stCondLst><p:cond delay="%d"/></p:stCondLst><p:childTnLst>%s</p:childTnLst></p:cTn></p:par>' % (self.nid(), start, "".join(effects)))
            cond = '<p:cond delay="indefinite"/>' if click["click"] else '<p:cond delay="indefinite"/><p:cond evt="onBegin" delay="0"><p:tn val="2"/></p:cond>'
            groups.append('<p:par><p:cTn id="%d" fill="hold"><p:stCondLst>%s</p:stCondLst><p:childTnLst>%s</p:childTnLst></p:cTn></p:par>' % (self.nid(), cond, "".join(subs)))
        return ('<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst>'
                '<p:seq concurrent="1" nextAc="seek"><p:cTn id="2" dur="indefinite" nodeType="mainSeq"><p:childTnLst>%s</p:childTnLst></p:cTn>'
                '<p:prevCondLst><p:cond evt="onPrev" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:prevCondLst>'
                '<p:nextCondLst><p:cond evt="onNext" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:nextCondLst></p:seq>'
                '</p:childTnLst></p:cTn></p:par></p:tnLst>%s</p:timing>' % ("".join(groups), bld))


def b_set(vis="visible", delay=0):
    return lambda t, tgt: ('<p:set><p:cBhvr><p:cTn id="%d" dur="1" fill="hold"><p:stCondLst><p:cond delay="%d"/></p:stCondLst></p:cTn><p:tgtEl>%s</p:tgtEl>'
                           '<p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val="%s"/></p:to></p:set>' % (t.nid(), delay, tgt, vis))


def b_effect(filt, transition="in", dur=500):
    return lambda t, tgt: '<p:animEffect transition="%s" filter="%s"><p:cBhvr><p:cTn id="%d" dur="%d"/><p:tgtEl>%s</p:tgtEl></p:cBhvr></p:animEffect>' % (transition, filt, t.nid(), dur, tgt)


def b_anim(attr, v0, v1, dur=500, extra=""):
    return lambda t, tgt: ('<p:anim calcmode="lin" valueType="num"><p:cBhvr additive="base"><p:cTn id="%d" dur="%d" fill="hold"%s/><p:tgtEl>%s</p:tgtEl>'
                           '<p:attrNameLst><p:attrName>%s</p:attrName></p:attrNameLst></p:cBhvr><p:tavLst><p:tav tm="0"><p:val><p:strVal val="%s"/></p:val></p:tav>'
                           '<p:tav tm="100000"><p:val><p:strVal val="%s"/></p:val></p:tav></p:tavLst></p:anim>' % (t.nid(), dur, extra, tgt, attr, v0, v1))


def appear():
    return (1, "entr", 0, [b_set()])


def fade(dur=500):
    return (10, "entr", 0, [b_set(), b_effect("fade", dur=dur)])


def fly_in(direction):
    sub, x0, y0 = {"left": (8, "0-#ppt_w/2", "#ppt_y"), "right": (2, "1+#ppt_w/2", "#ppt_y"), "top": (1, "#ppt_x", "0-#ppt_h/2"), "bottom": (4, "#ppt_x", "1+#ppt_h/2")}[direction]
    return (2, "entr", sub, [b_set(), b_anim("ppt_x", x0, "#ppt_x"), b_anim("ppt_y", y0, "#ppt_y")])


def wipe(direction):
    sub, filt = {"bottom": (4, "wipe(up)"), "left": (8, "wipe(right)"), "top": (1, "wipe(down)"), "right": (2, "wipe(left)")}[direction]
    return (22, "entr", sub, [b_set(), b_effect(filt)])


def zoom():
    return (53, "entr", 16, [b_set(), b_anim("ppt_w", "0", "#ppt_w"), b_anim("ppt_h", "0", "#ppt_h"), b_effect("fade")])


def float_in():
    return (42, "entr", 0, [b_set(), b_effect("fade", dur=1000), b_anim("ppt_x", "#ppt_x", "#ppt_x", 1000), b_anim("ppt_y", "#ppt_y+.1", "#ppt_y", 1000, ' decel="100000"')])


def fade_out():
    return (10, "exit", 0, [b_effect("fade", "out"), b_set("hidden", 499)])


def fly_out_right():
    return (2, "exit", 2, [b_anim("ppt_x", "#ppt_x", "1+#ppt_w/2"), b_anim("ppt_y", "#ppt_y", "#ppt_y"), b_set("hidden", 499)])


def bounce():  # an entrance we do not implement: falls back to fade
    return (26, "entr", 0, [b_set(), b_anim("ppt_y", "#ppt_y-1", "#ppt_y", 1000)])


def spin():  # emphasis: out of scope, takes time only
    return (8, "emph", 0, [lambda t, tgt: '<p:animRot by="21600000"><p:cBhvr><p:cTn id="%d" dur="2000" fill="hold"/><p:tgtEl>%s</p:tgtEl><p:attrNameLst><p:attrName>r</p:attrName></p:attrNameLst></p:cBhvr></p:animRot>' % (t.nid(), tgt)])


def add_timing(slide, steps, bld=""):
    """steps: list of (trigger, delay_ms, spid, effect, para) — PowerPoint's flat list."""
    t = Timing()
    click = None
    prev_end = 0
    for trig, delay, spid, eff, para in steps:
        preset, cls, sub, behaviors = eff
        dur = 0
        for b in behaviors:
            x = b(Timing(), "")
            import re
            m = [int(d) for d in re.findall(r'dur="(\d+)"', x)]
            ds = [int(d) for d in re.findall(r'delay="(\d+)"', x)]
            dur = max([dur] + m + [d + 1 for d in ds])
        node = {"click": "clickEffect", "with": "withEffect", "after": "afterEffect"}[trig]
        if trig == "click" or click is None:
            click = {"click": trig == "click", "subs": []}
            t.clicks.append(click)
            group_start = 0
            click["subs"].append([0, []])
            click_end = 0
        elif trig == "after":
            group_start = click_end
            click["subs"].append([group_start, []])
        sub_start = click["subs"][-1][0]
        e = t.effect(spid, preset, cls, sub, node, behaviors, delay, para)
        click["subs"][-1][1].append(e)
        click_end = max(click_end, sub_start + delay + dur)
    slide._element.append(frag(t.xml(bld)))


def transition(slide, kind, dur_ms, attrs=""):
    el = ('<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice xmlns:p14="http://schemas.microsoft.com/office/powerpoint/2010/main" Requires="p14">'
          '<p:transition spd="slow" p14:dur="%d">%s</p:transition></mc:Choice><mc:Fallback><p:transition spd="slow">%s</p:transition></mc:Fallback></mc:AlternateContent>'
          % (dur_ms, kind, kind if not kind.startswith("<p14:") else "<p:fade/>"))
    x = frag(el)
    timing = slide._element.find(qn("p:timing"))
    if timing is not None:
        timing.addprevious(x)
    else:
        slide._element.append(x)


def shape(slide, kind, x, y, w, h, text, rgb):
    sh = slide.shapes.add_shape(kind, Inches(x), Inches(y), Inches(w), Inches(h))
    sh.fill.solid()
    sh.fill.fore_color.rgb = RGBColor(*rgb)
    sh.text_frame.text = text
    return sh.shape_id


def make_anim():
    prs = new_deck()
    s = prs.slides.add_slide(prs.slide_layouts[5])
    s.shapes.title.text = "Appear, Fade, Fly In"
    a = shape(s, MSO_SHAPE.ROUNDED_RECTANGLE, 0.7, 2.0, 3.5, 2.5, "Appear (click)", (0x44, 0x72, 0xC4))
    b = shape(s, MSO_SHAPE.OVAL, 4.9, 2.0, 3.5, 2.5, "Fade (with)", (0xED, 0x7D, 0x31))
    c = shape(s, MSO_SHAPE.RIGHT_ARROW, 9.1, 2.0, 3.5, 2.5, "Fly In (after, 0.25 s)", (0x70, 0xAD, 0x47))
    add_timing(s, [("click", 0, a, appear(), None), ("with", 0, b, fade(), None), ("after", 250, c, fly_in("left"), None)])
    transition(s, "<p:fade/>", 700)
    notes(s, "Click 1: Appear + Fade together, then Fly In from the left.")

    s = prs.slides.add_slide(prs.slide_layouts[5])
    s.shapes.title.text = "Wipe, Zoom, Float In"
    a = shape(s, MSO_SHAPE.RECTANGLE, 0.7, 2.0, 3.5, 3.5, "Wipe from bottom", (0x5B, 0x9B, 0xD5))
    b = shape(s, MSO_SHAPE.STAR_5_POINT, 4.9, 2.0, 3.5, 3.5, "Zoom", (0xFF, 0xC0, 0x00))
    c = shape(s, MSO_SHAPE.HEXAGON, 9.1, 2.0, 3.5, 3.5, "Float In", (0xA5, 0xA5, 0xA5))
    add_timing(s, [("click", 0, a, wipe("bottom"), None), ("click", 0, b, zoom(), None), ("click", 0, c, float_in(), None)])
    transition(s, '<p:push dir="l"/>', 1000)

    s = prs.slides.add_slide(prs.slide_layouts[1])
    s.shapes.title.text = "Build by paragraph"
    body = s.placeholders[1]
    body.text_frame.text = "First point appears on click"
    for t in ["Second point", "Third point", "Fourth point flies in from the bottom"]:
        body.text_frame.add_paragraph().text = t
    spid = body.shape_id
    add_timing(s, [("click", 0, spid, fade(), 0), ("click", 0, spid, fade(), 1), ("click", 0, spid, fade(), 2), ("click", 0, spid, fly_in("bottom"), 3)],
               '<p:bldLst><p:bldP spid="%d" grpId="0" build="p"/></p:bldLst>' % spid)
    transition(s, '<p:wipe dir="r"/>', 800)
    notes(s, "Each click reveals one paragraph.")

    s = prs.slides.add_slide(prs.slide_layouts[5])
    s.shapes.title.text = "Exit effects and fallbacks"
    a = shape(s, MSO_SHAPE.OVAL, 0.7, 2.0, 3.0, 3.0, "Auto fade in", (0x44, 0x72, 0xC4))
    b = shape(s, MSO_SHAPE.RECTANGLE, 4.2, 2.0, 3.0, 3.0, "Fade out", (0xED, 0x7D, 0x31))
    c = shape(s, MSO_SHAPE.RECTANGLE, 7.7, 2.0, 2.4, 3.0, "Fly out", (0x70, 0xAD, 0x47))
    d = shape(s, MSO_SHAPE.DIAMOND, 10.4, 2.0, 2.6, 3.0, "Bounce → fade", (0x99, 0x33, 0x99))
    add_timing(s, [("after", 0, a, fade(), None), ("click", 0, b, fade_out(), None), ("with", 0, a, spin(), None), ("click", 500, c, fly_out_right(), None), ("click", 0, d, bounce(), None)])
    transition(s, "<p14:vortex dir=\"r\"/>", 1500)

    s = prs.slides.add_slide(prs.slide_layouts[5])
    s.shapes.title.text = "Push from bottom, no animations"
    shape(s, MSO_SHAPE.CLOUD, 4.0, 2.0, 5.0, 3.5, "Static", (0x5B, 0x9B, 0xD5))
    transition(s, '<p:push dir="u"/>', 600)

    s = prs.slides.add_slide(prs.slide_layouts[5])
    s.shapes.title.text = "Fade through black, Fly In from all sides"
    ids = [shape(s, MSO_SHAPE.OVAL, 1.0 + i * 3.0, 2.5, 2.2, 2.2, d, (0x44, 0x72, 0xC4)) for i, d in enumerate(["left", "right", "top", "bottom"])]
    add_timing(s, [("click", 0, ids[0], fly_in("left"), None), ("with", 200, ids[1], fly_in("right"), None), ("with", 400, ids[2], fly_in("top"), None), ("with", 600, ids[3], fly_in("bottom"), None)])
    transition(s, '<p:fade thruBlk="1"/>', 1000)
    prs.save(os.path.join(OUT, "anim.pptx"))


# ---------------------------------------------------------------- media
def tiny_mov(path, w=64, h=48, frames=30, fps=15):
    """Uncompressed QuickTime ('raw ' 24-bit) so avconvert can make an H.264 MP4 from it."""
    def box(t, payload):
        return struct.pack(">I4s", 8 + len(payload), t) + payload
    samples = []
    for f in range(frames):
        row = b""
        for y in range(h):
            for x in range(w):
                row += bytes(((x * 4 + f * 8) % 256, (y * 5) % 256, (f * 8) % 256))
        samples.append(row)
    ssize = len(samples[0])
    mdat_payload = b"".join(samples)
    ftyp = box(b"ftyp", b"qt  " + struct.pack(">I", 0x200) + b"qt  ")
    mdat = box(b"mdat", mdat_payload)
    data_off = len(ftyp) + 8
    ts = 600
    dur = frames * ts // fps
    mvhd = box(b"mvhd", struct.pack(">IIIII", 0, 0, 0, ts, dur) + struct.pack(">IH", 0x10000, 0x100) + b"\0" * 10 + struct.pack(">9I", 0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x40000000) + b"\0" * 24 + struct.pack(">I", 2))
    tkhd = box(b"tkhd", struct.pack(">IIIIII", 0xF, 0, 0, 1, 0, dur) + b"\0" * 8 + struct.pack(">hhH", 0, 0, 0) + b"\0\0" + struct.pack(">9I", 0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x40000000) + struct.pack(">II", w << 16, h << 16))
    mdhd = box(b"mdhd", struct.pack(">IIIIIHH", 0, 0, 0, fps, frames, 0, 0))
    hdlr = box(b"hdlr", struct.pack(">I4s4s", 0, b"mhlr", b"vide") + b"\0" * 12 + b"\0")
    vmhd = box(b"vmhd", struct.pack(">IHHHH", 1, 0x40, 0x8000, 0x8000, 0x8000))
    dref = box(b"dref", struct.pack(">II", 0, 1) + box(b"alis", struct.pack(">I", 1)))
    dinf = box(b"dinf", dref)
    desc = struct.pack(">6sH", b"\0" * 6, 1) + struct.pack(">HH4sII", 0, 0, b"appl", 0, 0x200) + struct.pack(">HHIIIH", w, h, 72 << 16, 72 << 16, 0, 1) + bytes([3]) + b"raw" + b"\0" * 28 + struct.pack(">hh", 24, -1)
    stsd = box(b"stsd", struct.pack(">II", 0, 1) + struct.pack(">I4s", 8 + len(desc), b"raw ") + desc)
    stts = box(b"stts", struct.pack(">IIII", 0, 1, frames, 1))
    stsc = box(b"stsc", struct.pack(">IIIII", 0, 1, 1, frames, 1))
    stsz = box(b"stsz", struct.pack(">III", 0, ssize, frames))
    stco = box(b"stco", struct.pack(">III", 0, 1, data_off))
    stbl = box(b"stbl", stsd + stts + stsc + stsz + stco)
    minf = box(b"minf", vmhd + hdlr + dinf + stbl)
    mdia = box(b"mdia", mdhd + box(b"hdlr", struct.pack(">I4s4s", 0, b"mhlr", b"vide") + b"\0" * 12 + b"\0") + minf)
    trak = box(b"trak", tkhd + mdia)
    moov = box(b"moov", mvhd + trak)
    with open(path, "wb") as f:
        f.write(ftyp + mdat + moov)


def make_media():
    tmp = tempfile.mkdtemp()
    mov = os.path.join(tmp, "src.mov")
    mp4 = os.path.join(tmp, "clip.mp4")
    tiny_mov(mov)
    ok = subprocess.run(["avconvert", "--source", mov, "--preset", "PresetLowQuality", "--output", mp4, "--replace"], capture_output=True).returncode == 0 and os.path.exists(mp4)
    if not ok:
        print("avconvert could not make the MP4; media.pptx skipped")
        return
    prs = new_deck()
    s = prs.slides.add_slide(prs.slide_layouts[5])
    s.shapes.title.text = "Embedded video"
    poster = os.path.join(tmp, "poster.png")
    Image.new("RGB", (64, 48), (40, 40, 160)).save(poster)
    s.shapes.add_movie(mp4, Inches(3.0), Inches(1.8), Inches(6.4), Inches(4.8), poster_frame_image=poster, mime_type="video/mp4")
    notes(s, "Video plays automatically.")
    prs.save(os.path.join(OUT, "media.pptx"))


# ---------------------------------------------------------------- embedded font, SmartArt, chart, misc
def eot_wrap(ttf, family, xor=False):
    """EOT (Embedded OpenType) v0x00020001 without MTX compression, optionally XOR-encrypted."""
    data = bytes(b ^ 0x50 for b in ttf) if xor else ttf
    def name(s):
        b = s.encode("utf-16-le")
        return struct.pack("<H", len(b)) + b
    flags = 0x10000000 if xor else 0
    head = struct.pack("<IIII", 0, len(ttf), 0x00020001, flags) + bytes(10) + struct.pack("<BB", 1, 0) + struct.pack("<IHH", 400, 0, 0x504C) + bytes(16) + bytes(8) + bytes(16)
    head += struct.pack("<H", 0) + name(family) + struct.pack("<H", 0) + name("Regular") + struct.pack("<H", 0) + name("Version 1") + struct.pack("<H", 0) + name(family) + struct.pack("<H", 0) + struct.pack("<H", 0) + struct.pack("<I", 0) + struct.pack("<I", 0)
    total = len(head) + len(data)
    head = struct.pack("<I", total) + head[4:]
    return head + data


def make_misc():
    prs = new_deck()
    s = blank(prs)
    textbox(s, 0.5, 0.5, 12, 1.2, "This line uses an embedded font (EVJ Embedded Mono)", 28, font="EVJ Embedded Mono")
    textbox(s, 0.5, 2.0, 12, 1.2, "XOR-encrypted EOT embedded font (EVJ Embedded Serif)", 28, font="EVJ Embedded Serif")
    with open(os.path.join(FONTS, "LiberationMono-Regular.ttf"), "rb") as f:
        mono = f.read()
    with open(os.path.join(FONTS, "LiberationSerif-Italic.ttf"), "rb") as f:
        serif = f.read()
    pres = prs.part
    lst = frag("<p:embeddedFontLst/>")
    for fam, blob in [("EVJ Embedded Mono", eot_wrap(mono, "EVJ Embedded Mono")), ("EVJ Embedded Serif", eot_wrap(serif, "EVJ Embedded Serif", xor=True))]:
        n = len(lst) + 1
        part = RawPart(PackURI("/ppt/fonts/font%d.fntdata" % n), "application/x-fontdata", pres.package, blob)
        rid = pres.relate_to(part, RT.FONT)
        lst.append(frag('<p:embeddedFont><p:font typeface="%s" pitchFamily="49" charset="0"/><p:regular r:id="%s"/></p:embeddedFont>' % (fam, rid)))
    pres._element.find(qn("p:notesSz")).addnext(lst)
    # Hyperlink + slide number field.
    tb = textbox(s, 0.5, 3.5, 12, 1.0, "", 24)
    p = tb.text_frame.paragraphs[0]
    r = p.add_run()
    r.text = "A hyperlink run"
    r.hyperlink.address = "https://example.com"
    r.font.size = Pt(24)
    p._p.append(frag('<a:r><a:rPr lang="en-US" sz="2400"/><a:t> — slide </a:t></a:r>'))
    p._p.append(frag('<a:fld id="{B6F15528-21DE-4FAA-801E-634DDDAF4B2B}" type="slidenum"><a:rPr lang="en-US" sz="2400"/><a:t>&lt;#&gt;</a:t></a:fld>'))
    from pptx.chart.data import CategoryChartData
    from pptx.enum.chart import XL_CHART_TYPE
    cd = CategoryChartData()
    cd.categories = ["A", "B", "C"]
    cd.add_series("S1", (1, 3, 2))
    s.shapes.add_chart(XL_CHART_TYPE.COLUMN_CLUSTERED, Inches(0.5), Inches(4.6), Inches(4), Inches(2.6), cd)
    textbox(s, 5.0, 5.0, 7, 1.0, "← a chart (out of scope: skipped without error)", 18)

    s = blank(prs)
    # SmartArt with a drawing cache (dsp:drawing) — the only part a renderer needs.
    dsp = ('<dsp:drawing xmlns:dsp="http://schemas.microsoft.com/office/drawing/2008/diagram" %s><dsp:spTree><dsp:nvGrpSpPr><dsp:cNvPr id="0" name=""/><dsp:cNvGrpSpPr/></dsp:nvGrpSpPr><dsp:grpSpPr/>' % NSDECL)
    for i, txt in enumerate(["Plan", "Build", "Show"]):
        dsp += ('<dsp:sp modelId="{%08d-0000-0000-0000-000000000000}"><dsp:nvSpPr><dsp:cNvPr id="0" name=""/><dsp:cNvSpPr/></dsp:nvSpPr>'
                '<dsp:spPr><a:xfrm><a:off x="%d" y="0"/><a:ext cx="2743200" cy="1828800"/></a:xfrm><a:prstGeom prst="roundRect"><a:avLst/></a:prstGeom>'
                '<a:solidFill><a:schemeClr val="accent%d"/></a:solidFill><a:ln><a:noFill/></a:ln></dsp:spPr>'
                '<dsp:txBody><a:bodyPr anchor="ctr"/><a:lstStyle/><a:p><a:pPr algn="ctr"/><a:r><a:rPr lang="en-US" sz="3200"><a:solidFill><a:schemeClr val="lt1"/></a:solidFill></a:rPr><a:t>%s</a:t></a:r></a:p></dsp:txBody></dsp:sp>'
                % (i, i * 3200400, i + 1, txt))
    dsp += "</dsp:spTree></dsp:drawing>"
    rid_dsp = add_part(s, "/ppt/diagrams/drawing1.xml", "application/vnd.ms-office.drawingml.diagramDrawing+xml", dsp.encode(), "http://schemas.microsoft.com/office/2007/relationships/diagramDrawing")
    rid_data = add_part(s, "/ppt/diagrams/data1.xml", "application/vnd.openxmlformats-officedocument.drawingml.diagramData+xml",
                        ('<dgm:dataModel xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram" %s><dgm:ptLst/><dgm:extLst><a:ext uri="http://schemas.microsoft.com/office/drawing/2008/diagram"><dsp:dataModelExt xmlns:dsp="http://schemas.microsoft.com/office/drawing/2008/diagram" relId="%s"/></a:ext></dgm:extLst></dgm:dataModel>' % (NSDECL, rid_dsp)).encode(), RT.DIAGRAM_DATA)
    gf = frag('<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="10" name="SmartArt"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>'
              '<p:xfrm><a:off x="1219200" y="2286000"/><a:ext cx="8686800" cy="1828800"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/diagram">'
              '<dgm:relIds xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram" r:dm="%s" r:lo="%s" r:qs="%s" r:cs="%s"/></a:graphicData></a:graphic></p:graphicFrame>' % (rid_data, rid_data, rid_data, rid_data))
    s.shapes._spTree.append(gf)
    textbox(s, 1.0, 0.5, 11, 1.0, "SmartArt drawn from its drawing cache", 28)
    hidden = blank(prs)
    hidden._element.set("show", "0")
    textbox(hidden, 1, 1, 10, 1, "Hidden slide", 28)
    prs.save(os.path.join(OUT, "misc.pptx"))


if __name__ == "__main__":
    os.makedirs(OUT, exist_ok=True)
    make_text()
    make_shapes()
    make_tables()
    make_images()
    make_anim()
    make_media()
    make_misc()
    for f in sorted(os.listdir(OUT)):
        print(f, os.path.getsize(os.path.join(OUT, f)))
