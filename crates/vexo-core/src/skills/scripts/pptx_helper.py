#!/usr/bin/env python3
"""Vexo Document Studio: pure-stdlib OOXML PPTX studio builder and verifier.

Works without python-pptx installed. Supports 6 designer themes with gradient
backgrounds, rounded shadow cards, 13 visual layouts (title, section, bullets,
cards, two_col, stats, timeline, process, comparison, chart, quote, table,
code, image/image_split), embedded PNG/JPG images, and deterministic geometry +
LibreOffice/Pillow pixel verification.
"""

from __future__ import annotations

import json
import math
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import zipfile
import zlib
from xml.sax.saxutils import escape as xml_escape
from xml.etree import ElementTree as ET

EMU_PER_INCH = 914400
EMU_PER_PT = 12700
SLIDE_W_EMU = 12192000
SLIDE_H_EMU = 6858000
SLIDE_W_IN = SLIDE_W_EMU / EMU_PER_INCH  # 13.3333
SLIDE_H_IN = SLIDE_H_EMU / EMU_PER_INCH  # 7.5

THEMES = {
    "midnight": {
        "bg": "0B1220",
        "bg_top": "080E1B",
        "bg_bot": "142340",
        "card": "132038",
        "card_alt": "1A2B4A",
        "border": "2C436D",
        "text": "F1F5F9",
        "muted": "94A3B8",
        "accent": "38BDF8",
        "accent2": "22D3EE",
        "warn": "F59E0B",
        "error": "F87171",
        "success": "34D399",
        "code_bg": "070C18",
        "header_fg": "08101F",
        "dark": True,
    },
    "obsidian": {
        "bg": "0E1118",
        "bg_top": "0A0C12",
        "bg_bot": "181F2E",
        "card": "171C26",
        "card_alt": "202736",
        "border": "343E54",
        "text": "F4F6FA",
        "muted": "94A3B8",
        "accent": "818CF8",
        "accent2": "38BDF8",
        "warn": "FBBF24",
        "error": "FB7185",
        "success": "4ADE80",
        "code_bg": "080A0F",
        "header_fg": "090C14",
        "dark": True,
    },
    "slate": {
        "bg": "151922",
        "bg_top": "12161F",
        "bg_bot": "202736",
        "card": "1F2532",
        "card_alt": "272F40",
        "border": "3E4A61",
        "text": "F3F4F6",
        "muted": "9CA3AF",
        "accent": "F97316",
        "accent2": "FACC15",
        "warn": "FBBF24",
        "error": "F87171",
        "success": "34D399",
        "code_bg": "0C0F16",
        "header_fg": "140E08",
        "dark": True,
    },
    "executive": {
        "bg": "F8FAFC",
        "bg_top": "FFFFFF",
        "bg_bot": "EDF2F7",
        "card": "FFFFFF",
        "card_alt": "F1F5F9",
        "border": "CBD5E1",
        "text": "0F172A",
        "muted": "475569",
        "accent": "1D4ED8",
        "accent2": "0284C7",
        "warn": "D97706",
        "error": "DC2626",
        "success": "059669",
        "code_bg": "0F172A",
        "header_fg": "FFFFFF",
        "dark": False,
    },
    "editorial": {
        "bg": "FBF8F3",
        "bg_top": "FDFBF7",
        "bg_bot": "F3ECE1",
        "card": "FFFFFF",
        "card_alt": "F5EFE4",
        "border": "DFD3C1",
        "text": "1F2937",
        "muted": "57534E",
        "accent": "B45309",
        "accent2": "9A3412",
        "warn": "C2410C",
        "error": "B91C1C",
        "success": "15803D",
        "code_bg": "1C1917",
        "header_fg": "FFFFFF",
        "dark": False,
    },
    "clean": {
        "bg": "FFFFFF",
        "bg_top": "FFFFFF",
        "bg_bot": "F4F8FB",
        "card": "F8FAFC",
        "card_alt": "EFF6FF",
        "border": "D4E0EC",
        "text": "111827",
        "muted": "4B5563",
        "accent": "0F766E",
        "accent2": "0284C7",
        "warn": "B45309",
        "error": "DC2626",
        "success": "059669",
        "code_bg": "1E293B",
        "header_fg": "FFFFFF",
        "dark": False,
    },
}

FONT_CANDIDATES = [
    "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/liberation-sans/LiberationSans-Regular.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/google-carlito-fonts/Carlito-Regular.ttf",
    "/usr/share/fonts/liberation-serif/LiberationSerif-Regular.ttf",
    "/usr/share/fonts/dejavu-serif-fonts/DejaVuSerif.ttf",
    "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf",
]

BOLD_FONT_CANDIDATES = [
    "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/liberation-sans/LiberationSans-Bold.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
    "/usr/share/fonts/google-carlito-fonts/Carlito-Bold.ttf",
] + FONT_CANDIDATES


def _hex_rgb(hex_str: str) -> tuple[int, int, int]:
    s = hex_str.strip().lstrip("#")
    return (int(s[0:2], 16), int(s[2:4], 16), int(s[4:6], 16))


def _encode_png_rgb(width: int, height: int, rows: list[bytes]) -> bytes:
    """Pure-stdlib RGB PNG encoder (zero external dependencies)."""
    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    raw = b"".join(b"\x00" + r for r in rows)
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(raw, 6))
        + chunk(b"IEND", b"")
    )


def _gradient_png_bytes(hex_top: str, hex_bot: str, w: int = 48, h: int = 27) -> bytes:
    rt, gt, bt = _hex_rgb(hex_top)
    rb, gb, bb = _hex_rgb(hex_bot)
    rows = []
    for y in range(h):
        t = y / max(1, h - 1)
        r = int(round(rt + (rb - rt) * t))
        g = int(round(gt + (gb - gt) * t))
        b = int(round(bt + (bb - bt) * t))
        rows.append(bytes([r, g, b]) * w)
    return _encode_png_rgb(w, h, rows)


def _emu(inches: float) -> int:
    return int(round(inches * EMU_PER_INCH))


def _load_font(size_px: int, bold: bool = False):
    try:
        from PIL import ImageFont

        candidates = BOLD_FONT_CANDIDATES if bold else FONT_CANDIDATES
        for path in candidates:
            if os.path.exists(path):
                try:
                    return ImageFont.truetype(path, size_px)
                except Exception:
                    continue
        return ImageFont.load_default()
    except Exception:
        return None


def _split_rich(text: str, size: float, color: str, bold: bool = False) -> list[dict]:
    """Split inline **bold**, *italic*, `code`, and 'Lead: rest' into OOXML runs."""
    s = str(text or "")
    if not s:
        return []
    # Preserve explicit **bold** markers as distinct styled runs.
    runs: list[dict] = []
    pos = 0
    pattern = re.compile(r"(\*\*[^*]+\*\*|`[^`]+`)")
    for m in pattern.finditer(s):
        if m.start() > pos:
            runs.append(
                {
                    "text": s[pos : m.start()],
                    "size": size,
                    "color": color,
                    "bold": bold,
                    "mono": False,
                }
            )
        tok = m.group(0)
        if tok.startswith("**") and tok.endswith("**") and len(tok) > 4:
            runs.append(
                {
                    "text": tok[2:-2],
                    "size": size,
                    "color": color,
                    "bold": True,
                    "mono": False,
                }
            )
        elif tok.startswith("`") and tok.endswith("`") and len(tok) > 2:
            runs.append(
                {
                    "text": tok[1:-1],
                    "size": max(8.5, size - 1.5),
                    "color": color,
                    "bold": bold,
                    "mono": True,
                }
            )
        pos = m.end()
    if pos < len(s):
        runs.append(
            {
                "text": s[pos:],
                "size": size,
                "color": color,
                "bold": bold,
                "mono": False,
            }
        )
    if not runs:
        return [{"text": s, "size": size, "color": color, "bold": bold, "mono": False}]
    return runs


def _lead_body_runs(
    text: str,
    size: float,
    color: str,
    bold_color: str,
    *,
    force_bold_all: bool = False,
) -> list[dict]:
    """If text starts with 'Short Lead: rest', bold the lead phrase automatically."""
    s = str(text or "").strip()
    if force_bold_all:
        return _split_rich(s, size, bold_color, bold=True)
    if ":" in s and not s.startswith("http"):
        head, rest = s.split(":", 1)
        if 0 < len(head.strip()) <= 42 and rest.strip():
            out = _split_rich(head.strip() + ":", size, bold_color, bold=True)
            out.extend(_split_rich(" " + rest.strip(), size, color, bold=False))
            return out
    return _split_rich(s, size, color, bold=False)


def measure_text_lines(text: str, font_pt: float, box_w_in: float) -> tuple[list[str], float]:
    """Measure wrapped lines and required height (inches) deterministically."""
    box_w_px = max(40, int(box_w_in * 96))
    px_size = max(10, int(round(font_pt * 96.0 / 72.0)))
    font = _load_font(px_size)
    lines_out: list[str] = []
    if font is not None:
        for para in str(text).splitlines() or [""]:
            if not para.strip():
                lines_out.append("")
                continue
            current = ""
            for word in para.split():
                trial = word if not current else f"{current} {word}"
                try:
                    width = font.getlength(trial)
                except Exception:
                    width = len(trial) * px_size * 0.56
                if width <= box_w_px or not current:
                    current = trial
                else:
                    lines_out.append(current)
                    current = word
            if current:
                lines_out.append(current)
    else:
        chars_per_line = max(12, int(box_w_px / (px_size * 0.55)))
        for para in str(text).splitlines() or [""]:
            if not para:
                lines_out.append("")
                continue
            start = 0
            while start < len(para):
                lines_out.append(para[start : start + chars_per_line])
                start += chars_per_line
    line_h_in = (font_pt * 1.28) / 72.0
    return lines_out, max(1, len(lines_out)) * line_h_in


def _xfrm(x_in: float, y_in: float, w_in: float, h_in: float) -> str:
    return (
        f'<a:xfrm><a:off x="{_emu(x_in)}" y="{_emu(y_in)}"/>'
        f'<a:ext cx="{_emu(w_in)}" cy="{_emu(h_in)}"/></a:xfrm>'
    )


def _sp_shape(
    shape_id: int,
    name: str,
    x: float,
    y: float,
    w: float,
    h: float,
    fill_hex: str | None = None,
    border_hex: str | None = None,
    prst: str = "rect",
    *,
    radius: float | None = None,
    fill_alpha: int | None = None,
    shadow: bool = False,
    line_width_pt: float = 1.0,
) -> str:
    if fill_hex and fill_alpha is not None:
        fill_xml = (
            f'<a:solidFill><a:srgbClr val="{fill_hex}">'
            f'<a:alpha val="{max(1, min(100, fill_alpha)) * 1000}"/></a:srgbClr></a:solidFill>'
        )
    elif fill_hex:
        fill_xml = f'<a:solidFill><a:srgbClr val="{fill_hex}"/></a:solidFill>'
    else:
        fill_xml = "<a:noFill/>"

    ln_w = max(6350, int(round(line_width_pt * 12700)))
    ln_xml = (
        f'<a:ln w="{ln_w}"><a:solidFill><a:srgbClr val="{border_hex}"/></a:solidFill></a:ln>'
        if border_hex
        else "<a:ln><a:noFill/></a:ln>"
    )
    av_xml = ""
    if prst == "roundRect" and radius is not None:
        adj = max(1000, min(25000, int(round(radius * 10000))))
        av_xml = f'<a:avLst><a:gd name="adj" fmla="val {adj}"/></a:avLst>'
    else:
        av_xml = "<a:avLst/>"
    effect_xml = ""
    if shadow:
        effect_xml = (
            '<a:effectLst><a:outerShdw blurRad="88900" dist="25400" dir="5400000" '
            'algn="t" rotWithShape="0"><a:srgbClr val="000000">'
            '<a:alpha val="26000"/></a:srgbClr></a:outerShdw></a:effectLst>'
        )
    return (
        "<p:sp>"
        f'<p:nvSpPr><p:cNvPr id="{shape_id}" name="{xml_escape(name)}"/>'
        "<p:cNvSpPr/><p:nvPr/></p:nvSpPr>"
        f'<p:spPr>{_xfrm(x, y, w, h)}<a:prstGeom prst="{prst}">{av_xml}</a:prstGeom>'
        f"{fill_xml}{ln_xml}{effect_xml}</p:spPr>"
        "</p:sp>"
    )


def _card(
    shape_id: int,
    name: str,
    x: float,
    y: float,
    w: float,
    h: float,
    theme: dict,
    *,
    fill: str | None = None,
    border: str | None = None,
) -> str:
    return _sp_shape(
        shape_id,
        name,
        x,
        y,
        w,
        h,
        fill_hex=fill or theme["card"],
        border_hex=border or theme["border"],
        prst="roundRect",
        radius=0.08,
        shadow=True,
        line_width_pt=0.85,
    )


def _text_box(
    shape_id: int,
    name: str,
    x: float,
    y: float,
    w: float,
    h: float,
    paragraphs: list[dict],
    *,
    valign: str = "t",
    pad_x: float = 0.08,
    pad_y: float = 0.05,
    fill_hex: str | None = None,
    border_hex: str | None = None,
    prst: str = "rect",
) -> str:
    fill_xml = (
        f'<a:solidFill><a:srgbClr val="{fill_hex}"/></a:solidFill>'
        if fill_hex
        else "<a:noFill/>"
    )
    ln_xml = (
        f'<a:ln w="12700"><a:solidFill><a:srgbClr val="{border_hex}"/></a:solidFill></a:ln>'
        if border_hex
        else "<a:ln><a:noFill/></a:ln>"
    )
    p_xml = []
    for para in paragraphs:
        align = para.get("align", "l")
        space_after = int(round(float(para.get("space_after", 4.0)) * 100))
        line_spc = int(round(float(para.get("line_spacing", 1.15)) * 100000))
        ppr_extra = f'<a:lnSpc><a:spcPct val="{line_spc}"/></a:lnSpc><a:spcAft><a:spcPts val="{space_after}"/></a:spcAft>'
        runs = para.get("runs")
        if runs is None:
            runs = [
                {
                    "text": para.get("text", ""),
                    "size": para.get("size", 18),
                    "bold": para.get("bold", False),
                    "italic": para.get("italic", False),
                    "color": para.get("color", "F1F5F9"),
                    "mono": para.get("mono", False),
                }
            ]
        r_xml = []
        for r in runs:
            sz = int(round(float(r.get("size", 18)) * 100))
            bold = ' b="1"' if r.get("bold") else ""
            italic = ' i="1"' if r.get("italic") else ""
            color = r.get("color", "F1F5F9")
            font_face = "DejaVu Sans Mono" if r.get("mono") else "Liberation Sans"
            txt = xml_escape(str(r.get("text", "")))
            r_xml.append(
                f'<a:r><a:rPr lang="en-US" sz="{sz}"{bold}{italic} dirty="0">'
                f'<a:solidFill><a:srgbClr val="{color}"/></a:solidFill>'
                f'<a:latin typeface="{font_face}"/></a:rPr>'
                f"<a:t>{txt}</a:t></a:r>"
            )
        if para.get("bullet"):
            bcolor = para.get("bullet_color", "38BDF8")
            ppr = (
                f'<a:pPr algn="{align}" marL="228600" indent="-171450">{ppr_extra}'
                f'<a:buClr><a:srgbClr val="{bcolor}"/></a:buClr>'
                '<a:buSzPct val="90000"/><a:buFont typeface="Arial"/><a:buChar char="•"/></a:pPr>'
            )
        else:
            ppr = f'<a:pPr algn="{align}">{ppr_extra}</a:pPr>'
        p_xml.append(f"<a:p>{ppr}{''.join(r_xml)}</a:p>")

    return (
        "<p:sp>"
        f'<p:nvSpPr><p:cNvPr id="{shape_id}" name="{xml_escape(name)}"/>'
        '<p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr>'
        f'<p:spPr>{_xfrm(x, y, w, h)}<a:prstGeom prst="{prst}"><a:avLst/></a:prstGeom>'
        f"{fill_xml}{ln_xml}</p:spPr>"
        f'<p:txBody><a:bodyPr wrap="square" lIns="{_emu(pad_x)}" rIns="{_emu(pad_x)}" '
        f'tIns="{_emu(pad_y)}" bIns="{_emu(pad_y)}" anchor="{valign}"/>'
        f"<a:lstStyle/>{''.join(p_xml)}</p:txBody>"
        "</p:sp>"
    )


def _picture(
    shape_id: int,
    name: str,
    r_id: str,
    x: float,
    y: float,
    w: float,
    h: float,
) -> str:
    return (
        "<p:pic>"
        f'<p:nvPicPr><p:cNvPr id="{shape_id}" name="{xml_escape(name)}"/>'
        '<p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr>'
        f'<p:blipFill><a:blip r:embed="{r_id}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>'
        f"<p:spPr>{_xfrm(x, y, w, h)}"
        '<a:prstGeom prst="roundRect"><a:avLst><a:gd name="adj" fmla="val 4000"/></a:avLst></a:prstGeom>'
        "</p:spPr>"
        "</p:pic>"
    )


def _table_frame(
    shape_id: int,
    name: str,
    x: float,
    y: float,
    w: float,
    h: float,
    headers: list[str],
    rows: list[list[str]],
    theme: dict,
) -> str:
    all_rows = [headers] + rows if headers else rows
    ncols = max((len(r) for r in all_rows), default=1)
    nrows = max(1, len(all_rows))
    row_h = max(0.34, min(0.62, (h - 0.04) / nrows))
    col_w = (w - 0.04) / ncols
    grid = "".join(f'<a:gridCol w="{_emu(col_w)}"/>' for _ in range(ncols))
    tr_xml = []
    for ridx, row in enumerate(all_rows):
        is_hdr = headers and ridx == 0
        fill = theme["accent"] if is_hdr else (theme["card"] if ridx % 2 else theme["card_alt"])
        tc_xml = []
        for cidx in range(ncols):
            val = str(row[cidx]) if cidx < len(row) else ""
            cell_font = min(13, max(10, int(col_w * 17)))
            bold_attr = ' b="1"' if (is_hdr or cidx == 0) else ""
            if is_hdr:
                text_hex = theme["header_fg"]
            elif cidx == 0:
                text_hex = theme["text"]
            else:
                text_hex = theme["text"] if theme["dark"] else theme["text"]
            tc_xml.append(
                "<a:tc>"
                f'<a:txBody><a:bodyPr wrap="square" lIns="73152" rIns="73152" tIns="48000" bIns="48000"/>'
                "<a:lstStyle/>"
                f'<a:p><a:pPr algn="l"/><a:r><a:rPr lang="en-US" sz="{cell_font * 100}"'
                f'{bold_attr} dirty="0">'
                f'<a:solidFill><a:srgbClr val="{text_hex}"/></a:solidFill>'
                "</a:rPr>"
                f"<a:t>{xml_escape(val)}</a:t></a:r></a:p></a:txBody>"
                f'<a:tcPr marL="73152" marR="73152" anchor="ctr">'
                f'<a:lnL w="6350"><a:solidFill><a:srgbClr val="{theme["border"]}"/></a:solidFill></a:lnL>'
                f'<a:lnR w="6350"><a:solidFill><a:srgbClr val="{theme["border"]}"/></a:solidFill></a:lnR>'
                f'<a:lnT w="6350"><a:solidFill><a:srgbClr val="{theme["border"]}"/></a:solidFill></a:lnT>'
                f'<a:lnB w="6350"><a:solidFill><a:srgbClr val="{theme["border"]}"/></a:solidFill></a:lnB>'
                f'<a:solidFill><a:srgbClr val="{fill}"/></a:solidFill>'
                "</a:tcPr></a:tc>"
            )
        tr_xml.append(f'<a:tr h="{_emu(row_h)}">{"".join(tc_xml)}</a:tr>')
    col_w_emu = _emu(w - 0.04)
    row_h_emu = _emu(row_h * nrows)
    return (
        "<p:graphicFrame>"
        f'<p:nvGraphicFramePr><p:cNvPr id="{shape_id}" name="{xml_escape(name)}"/>'
        '<p:cNvGraphicFramePr><a:graphicFrameLocks noGrp="1"/></p:cNvGraphicFramePr>'
        "<p:nvPr/></p:nvGraphicFramePr>"
        f"<p:xfrm><a:off x=\"{_emu(x)}\" y=\"{_emu(y)}\"/>"
        f'<a:ext cx="{col_w_emu}" cy="{row_h_emu}"/></p:xfrm>'
        '<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table">'
        '<a:tbl><a:tblPr firstRow="1" bandRow="1"/>'
        f"<a:tblGrid>{grid}</a:tblGrid>{''.join(tr_xml)}</a:tbl>"
        "</a:graphicData></a:graphic></p:graphicFrame>"
    )


def _slide_bg(color_hex: str, gradient_rel_id: str | None = None) -> str:
    if gradient_rel_id:
        return (
            "<p:bg><p:bgPr><a:blipFill rotWithShape=\"1\">"
            f'<a:blip r:embed="{gradient_rel_id}"/>'
            "<a:stretch><a:fillRect/></a:stretch></a:blipFill>"
            "<a:effectLst/></p:bgPr></p:bg>"
        )
    return (
        f'<p:bg><p:bgPr><a:solidFill><a:srgbClr val="{color_hex}"/></a:solidFill>'
        "<a:effectLst/></p:bgPr></p:bg>"
    )


def _fit_paragraphs(
    lines: list[str],
    box_w: float,
    box_h: float,
    init_pt: float,
    min_pt: float,
    color: str,
    *,
    bullet: bool = False,
    bullet_color: str = "38BDF8",
    bold_color: str | None = None,
    rich_lead: bool = False,
    align: str = "l",
    space_after: float = 4.0,
) -> tuple[list[dict], bool]:
    pt = init_pt
    bc = bold_color or color
    while pt >= min_pt:
        total_h = 0.0
        for ln in lines:
            _, h_in = measure_text_lines(ln, pt, box_w)
            total_h += h_in + 0.08
        if total_h <= box_h:
            paras = []
            for ln in lines:
                if rich_lead:
                    runs = _lead_body_runs(ln, pt, color, bc)
                else:
                    runs = _split_rich(ln, pt, color)
                paras.append(
                    {
                        "runs": runs,
                        "align": align,
                        "bullet": bullet,
                        "bullet_color": bullet_color,
                        "space_after": space_after,
                    }
                )
            return paras, False
        pt -= 1.0
    paras = []
    for ln in lines:
        runs = (
            _lead_body_runs(ln, min_pt, color, bc)
            if rich_lead
            else _split_rich(ln, min_pt, color)
        )
        paras.append(
            {
                "runs": runs,
                "align": align,
                "bullet": bullet,
                "bullet_color": bullet_color,
                "space_after": space_after,
            }
        )
    return paras, True


def _render_chart_png(
    bars: list[dict],
    theme: dict,
    chart_type: str = "bar",
    width: int = 1040,
    height: int = 680,
) -> bytes:
    """Generate a crisp, modern antialiased chart PNG (Pillow) with pure-stdlib vector fallback."""
    bg_rgb = _hex_rgb(theme["card"])
    card_alt_rgb = _hex_rgb(theme["card_alt"])
    text_rgb = _hex_rgb(theme["text"])
    muted_rgb = _hex_rgb(theme["muted"])
    border_rgb = _hex_rgb(theme["border"])
    accent_rgb = _hex_rgb(theme["accent"])
    accent2_rgb = _hex_rgb(theme["accent2"])
    warn_rgb = _hex_rgb(theme["warn"])
    palette = [accent_rgb, accent2_rgb, warn_rgb, _hex_rgb(theme["success"]), _hex_rgb(theme["error"])]

    values = [float(b.get("value", 0.0)) for b in bars]
    max_val = max(values) if values and max(values) > 0 else 1.0

    try:
        from PIL import Image, ImageDraw

        img = Image.new("RGB", (width, height), bg_rgb)
        draw = ImageDraw.Draw(img)
        font_val = _load_font(24, bold=True)
        font_lbl = _load_font(20, bold=False)

        pad_l, pad_r, pad_t, pad_b = 64, 56, 46, 72
        plot_w = width - pad_l - pad_r
        plot_h = height - pad_t - pad_b

        # Subtle horizontal gridlines
        for g in range(5):
            gy = int(pad_t + plot_h * g / 4)
            draw.line([(pad_l, gy), (width - pad_r, gy)], fill=border_rgb, width=1)

        n = max(1, len(bars))
        if chart_type == "columns":
            slot_w = plot_w / n
            bar_w = int(min(120, slot_w * 0.54))
            for i, b in enumerate(bars):
                v = float(b.get("value", 0.0))
                bh = int(round((v / max_val) * (plot_h - 42)))
                cx = int(pad_l + slot_w * (i + 0.5))
                x0 = cx - bar_w // 2
                y0 = pad_t + plot_h - bh
                col = _hex_rgb(b["color"]) if b.get("color") else palette[i % len(palette)]
                draw.rounded_rectangle([x0, y0, x0 + bar_w, pad_t + plot_h], radius=10, fill=col)
                # Value label
                val_txt = f"{b.get('value')}{b.get('unit', '')}"
                tw = draw.textlength(val_txt, font=font_val)
                draw.text((cx - tw / 2, max(4, y0 - 32)), val_txt, font=font_val, fill=text_rgb)
                # Category label
                lbl = str(b.get("label", ""))
                if len(lbl) > 16:
                    lbl = lbl[:15] + "…"
                lw = draw.textlength(lbl, font=font_lbl)
                draw.text((cx - lw / 2, pad_t + plot_h + 18), lbl, font=font_lbl, fill=muted_rgb)
        else:
            # Horizontal bar chart - clean, readable for mixed-length labels
            row_h = plot_h / n
            bar_h = int(min(56, max(20, row_h * 0.56)))
            label_col_w = int(min(300, max(160, plot_w * 0.30)))
            track_x0 = pad_l + label_col_w + 18
            track_w = max(120, width - pad_r - track_x0 - 112)
            for i, b in enumerate(bars):
                v = float(b.get("value", 0.0))
                cy = int(pad_t + row_h * (i + 0.5))
                lbl = str(b.get("label", ""))
                if len(lbl) > 24:
                    lbl = lbl[:23] + "…"
                draw.text((pad_l, cy - 14), lbl, font=font_lbl, fill=text_rgb)
                draw.rounded_rectangle(
                    [track_x0, cy - bar_h // 2, track_x0 + track_w, cy + bar_h // 2],
                    radius=bar_h // 2,
                    fill=card_alt_rgb,
                )
                bw = max(14, int(round((v / max_val) * track_w)))
                col = _hex_rgb(b["color"]) if b.get("color") else palette[i % len(palette)]
                draw.rounded_rectangle(
                    [track_x0, cy - bar_h // 2, track_x0 + bw, cy + bar_h // 2],
                    radius=bar_h // 2,
                    fill=col,
                )
                val_txt = f"{b.get('value')}{b.get('unit', '')}"
                draw.text(
                    (track_x0 + bw + 14, cy - 13),
                    val_txt,
                    font=font_val,
                    fill=text_rgb,
                )

        tmp = tempfile.NamedTemporaryFile(suffix=".png", delete=False)
        tmp.close()
        try:
            img.save(tmp.name, format="PNG")
            with open(tmp.name, "rb") as f:
                return f.read()
        finally:
            try:
                os.unlink(tmp.name)
            except OSError:
                pass
    except Exception:
        # Pure-stdlib fallback: draw crisp solid vector bars into a small PNG grid.
        w, h = 64, 36
        px = [[bg_rgb for _ in range(w)] for _ in range(h)]
        bar_w = max(2, (w - 8) // max(1, len(bars)))
        for i, b in enumerate(bars):
            col = _hex_rgb(b["color"]) if b.get("color") else palette[i % len(palette)]
            frac = min(1.0, max(0.02, float(b.get("value", 0.0)) / max_val))
            bh = max(1, int(round(frac * (h - 6))))
            x0 = 4 + i * bar_w
            for yy in range(h - 2 - bh, h - 2):
                for xx in range(x0, min(w - 2, x0 + bar_w - 1)):
                    px[yy][xx] = col
        return _encode_png_rgb(w, h, [bytes(c for rgb in row for c in rgb) for row in px])


def _normalize_bars(raw_bars) -> list[dict]:
    bars: list[dict] = []
    if isinstance(raw_bars, dict):
        for k, v in raw_bars.items():
            if isinstance(v, dict):
                bars.append({"label": str(k), **v})
            else:
                bars.append({"label": str(k), "value": v})
    elif isinstance(raw_bars, list):
        for item in raw_bars:
            if isinstance(item, dict):
                bars.append(item)
            elif isinstance(item, (list, tuple)) and len(item) >= 2:
                bars.append({"label": str(item[0]), "value": item[1]})
    return bars[:8]


def _emit_header_and_footer(
    shapes: list[str],
    sid: int,
    idx: int,
    total: int,
    slide: dict,
    deck_title: str,
    theme: dict,
) -> int:
    # Trim minimal top accent bar + subtle slide page badge at bottom-right (no footer overlap with body).
    shapes.append(_sp_shape(sid, "TopAccent", 0.0, 0.0, SLIDE_W_IN, 0.065, theme["accent"]))
    sid += 1
    shapes.append(
        _text_box(
            sid,
            "SlideNumber",
            SLIDE_W_IN - 1.15,
            SLIDE_H_IN - 0.42,
            0.85,
            0.28,
            [{"runs": _split_rich(f"{idx + 1:02d} / {total:02d}", 9.5, theme["muted"]), "align": "r"}],
            pad_x=0.02,
            pad_y=0.01,
        )
    )
    sid += 1
    # Keep tiny structural anchors for verify_deck compatibility without cluttering visual layout.
    deck_mark = str(slide.get("kicker") or deck_title or "Presentation")[:60]
    shapes.append(
        _text_box(
            sid,
            "FooterBadge",
            0.55,
            SLIDE_H_IN - 0.40,
            6.2,
            0.26,
            [{"runs": _split_rich(deck_mark, 8.5, theme["muted"])}],
            pad_x=0.01,
            pad_y=0.0,
        )
    )
    sid += 1
    return sid


def _build_slide_xml(
    slide: dict,
    idx: int,
    total: int,
    deck_title: str,
    theme: dict,
    media_registry: dict,
    slide_dir: str,
) -> tuple[str, list[str], list[tuple[str, str]]]:
    layout = str(slide.get("layout", "cards")).strip().lower()
    shapes: list[str] = []
    warnings: list[str] = []
    slide_rels: list[tuple[str, str]] = []  # (rId, target path under ../)
    sid = 2

    def add_media(target_path: str, file_bytes: bytes) -> str:
        key = os.path.abspath(target_path)
        if key not in media_registry:
            ext = os.path.splitext(key)[1].lower()
            if ext not in (".png", ".jpg", ".jpeg"):
                ext = ".png"
            fname = f"img{len(media_registry) + 1}{ext}"
            media_registry[key] = (fname, file_bytes)
        fname, _ = media_registry[key]
        rid = f"rIdMedia{len(slide_rels) + 2}"
        slide_rels.append((rid, f"../media/{fname}"))
        return rid

    # Background gradient image relation (rId1 reserved for bg).
    grad_png = _gradient_png_bytes(theme["bg_top"], theme["bg_bot"])
    slide_rels.append(("rId1", "../media/bg_gradient.png"))
    bg_rel_id = "rId1"

    sid = _emit_header_and_footer(shapes, sid, idx, total, slide, deck_title, theme)

    title = str(slide.get("title", "")).strip()
    subtitle = str(slide.get("subtitle", "")).strip()
    accent = str(slide.get("accent_color") or theme["accent"])
    accent2 = str(slide.get("accent_color2") or theme["accent2"])

    if layout == "title":
        # Decorative geometric backdrop on right side
        shapes.append(
            _sp_shape(
                sid,
                "HeroGlowOrb",
                9.35,
                0.95,
                3.1,
                3.1,
                fill_hex=accent,
                fill_alpha=14,
                prst="ellipse",
            )
        )
        sid += 1
        shapes.append(
            _sp_shape(
                sid,
                "HeroRing",
                10.05,
                1.65,
                2.45,
                2.45,
                fill_hex=accent2,
                fill_alpha=16,
                border_hex=accent,
                prst="ellipse",
                line_width_pt=1.4,
            )
        )
        sid += 1
        shapes.append(
            _sp_shape(
                sid,
                "HeroPill",
                10.52,
                2.45,
                1.5,
                0.42,
                fill_hex=accent,
                fill_alpha=26,
                prst="roundRect",
                radius=0.3,
            )
        )
        sid += 1
        shapes.append(
            _sp_shape(
                sid,
                "LeftEdgeGlow",
                0.0,
                0.065,
                0.14,
                SLIDE_H_IN,
                fill_hex=accent,
                fill_alpha=75,
            )
        )
        sid += 1

        sh = str(slide.get("section_label") or "OVERVIEW").upper()
        shapes.append(
            _sp_shape(
                sid,
                "KickerPill",
                0.78,
                1.25,
                max(1.8, min(4.5, 0.16 * len(sh) + 0.55)),
                0.40,
                fill_hex=accent,
                fill_alpha=22,
                border_hex=accent,
                prst="roundRect",
                radius=0.35,
            )
        )
        sid += 1
        shapes.append(
            _text_box(
                sid,
                "Kicker",
                0.78,
                1.25,
                9.2,
                0.40,
                [{"runs": _split_rich(sh, 12.5, accent, bold=True), "align": "l"}],
                valign="ctr",
                pad_x=0.12,
                pad_y=0.02,
            )
        )
        sid += 1
        t_paras, clamp = _fit_paragraphs(
            [title or "Presentation Title"],
            8.6,
            2.3,
            42.0,
            26.0,
            theme["text"],
            rich_lead=False,
        )
        for p in t_paras:
            for r in p["runs"]:
                r["bold"] = True
        if clamp:
            warnings.append(f"slide {idx + 1}: title clamped at minimum size")
        shapes.append(_text_box(sid, "MainTitle", 0.78, 1.85, 8.7, 2.35, t_paras, pad_x=0.04))
        sid += 1
        shapes.append(_sp_shape(sid, "TitleRule", 0.82, 4.35, 1.65, 0.07, accent))
        sid += 1
        if subtitle:
            s_paras, clamp_s = _fit_paragraphs(
                [subtitle], 8.4, 1.4, 19.0, 13.5, theme["muted"]
            )
            if clamp_s:
                warnings.append(f"slide {idx + 1}: subtitle clamped at minimum size")
            shapes.append(_text_box(sid, "Subtitle", 0.78, 4.62, 8.6, 1.45, s_paras, pad_x=0.04))
            sid += 1
        elif slide.get("notes"):
            shapes.append(
                _text_box(
                    sid,
                    "Notes",
                    0.78,
                    4.62,
                    8.6,
                    1.25,
                    [{"runs": _split_rich(str(slide.get("notes")), 15, theme["muted"])}],
                )
            )
            sid += 1

    elif layout == "section":
        # Giant translucent chapter numeral right side
        num_txt = f"{idx:02d}"
        shapes.append(
            _text_box(
                sid,
                "SectionNumeral",
                8.2,
                1.3,
                4.4,
                3.6,
                [{"runs": [{"text": num_txt, "size": 128, "bold": True, "color": accent}]}],
                valign="ctr",
                pad_x=0.0,
                pad_y=0.0,
            )
        )
        sid += 1
        shapes.append(_sp_shape(sid, "SectionBar", 0.85, 2.05, 0.12, 1.9, accent))
        sid += 1
        kicker = str(slide.get("section_label") or f"PART {idx:02d}").upper()
        shapes.append(
            _text_box(
                sid,
                "SectionKicker",
                1.15,
                2.05,
                6.8,
                0.45,
                [{"runs": _split_rich(kicker, 13.5, accent2, bold=True)}],
                pad_x=0.02,
            )
        )
        sid += 1
        t_paras, _ = _fit_paragraphs([title or "Section"], 6.9, 1.9, 36.0, 24.0, theme["text"])
        for p in t_paras:
            for r in p["runs"]:
                r["bold"] = True
        shapes.append(_text_box(sid, "SectionTitle", 1.15, 2.55, 7.0, 1.95, t_paras))
        sid += 1
        if subtitle:
            shapes.append(
                _text_box(
                    sid,
                    "SectionSub",
                    1.15,
                    4.55,
                    6.8,
                    1.1,
                    [{"runs": _split_rich(subtitle, 16.5, theme["muted"])}],
                )
            )
            sid += 1

    elif layout in ("cards", "grid", "bullets", "bullet"):
        # Upgraded numbered visual cards for both `bullets` and `cards`/`grid`!
        t_paras, _ = _fit_paragraphs([title or "Overview"], 11.7, 0.95, 28.0, 20.0, theme["text"])
        for p in t_paras:
            for r in p["runs"]:
                r["bold"] = True
        shapes.append(_text_box(sid, "Heading", 0.62, 0.42, 11.8, 0.96, t_paras, pad_x=0.02))
        sid += 1
        shapes.append(_sp_shape(sid, "TitleRule", 0.64, 1.34, 1.35, 0.055, accent))
        sid += 1

        raw_items = slide.get("cards") or slide.get("bullets") or slide.get("items") or []
        items: list[dict] = []
        for item in raw_items[:6]:
            if isinstance(item, dict):
                items.append(item)
            else:
                items.append({"text": str(item)})
        if not items:
            items = [{"title": "Overview", "text": title or "Key idea"}]

        n = len(items)
        if n <= 2:
            cols, rows_n = n, 1
        elif n == 3:
            if layout in ("cards", "grid"):
                cols, rows_n = 3, 1
            else:
                cols, rows_n = 3, 1
        elif n == 4:
            cols, rows_n = 2, 2
        else:
            cols, rows_n = 2, 2
            items = items[:4]
            n = 4

        area_x, area_y = 0.64, 1.58
        area_w, area_h = 12.05, 5.32
        gap_x, gap_y = 0.28, 0.24
        cw = (area_w - gap_x * (cols - 1)) / cols
        ch = (area_h - gap_y * (rows_n - 1)) / rows_n
        for ci, item in enumerate(items):
            r_i, c_i = divmod(ci, cols)
            cx = area_x + c_i * (cw + gap_x)
            cy = area_y + r_i * (ch + gap_y)
            shapes.append(_card(sid, f"CardBg{ci}", cx, cy, cw, ch, theme))
            sid += 1
            stripe_col = accent if ci % 2 == 0 else accent2
            shapes.append(
                _sp_shape(
                    sid,
                    f"CardStripe{ci}",
                    cx,
                    cy,
                    cw,
                    0.07,
                    stripe_col,
                    prst="roundRect",
                    radius=0.4,
                )
            )
            sid += 1
            num_badge = f"{ci + 1:02d}"
            shapes.append(
                _text_box(
                    sid,
                    f"CardNum{ci}",
                    cx + 0.16,
                    cy + 0.20,
                    0.62,
                    0.34,
                    [{"runs": _split_rich(num_badge, 11.5, stripe_col, bold=True)}],
                    pad_x=0.0,
                    pad_y=0.0,
                )
            )
            sid += 1
            raw_text = str(item.get("text") or item.get("body") or "")
            card_title = str(item.get("title") or "").strip()
            if card_title:
                shapes.append(
                    _text_box(
                        sid,
                        f"CardHead{ci}",
                        cx + 0.78,
                        cy + 0.16,
                        cw - 0.94,
                        0.42,
                        [{"runs": _split_rich(card_title, 15.5, theme["text"], bold=True)}],
                        pad_x=0.02,
                        pad_y=0.02,
                    )
                )
                sid += 1
                body_y = cy + 0.64
                body_h = ch - 0.78
                body_text = raw_text
            else:
                body_y = cy + 0.54
                body_h = ch - 0.66
                body_text = raw_text or card_title
            if body_text:
                paras, clamped = _fit_paragraphs(
                    [body_text],
                    cw - 0.36,
                    body_h,
                    13.5 if cols >= 3 else 14.5,
                    10.5,
                    theme["muted"] if theme["dark"] else theme["text"],
                    rich_lead=True,
                    bold_color=theme["text"],
                )
                if clamped:
                    warnings.append(f"slide {idx + 1} card {ci + 1}: text clamped")
                shapes.append(
                    _text_box(
                        sid,
                        f"CardBody{ci}",
                        cx + 0.16,
                        body_y,
                        cw - 0.32,
                        body_h,
                        paras,
                    )
                )
                sid += 1

    elif layout == "two_col":
        t_paras, _ = _fit_paragraphs([title or "Overview"], 11.7, 0.95, 28.0, 20.0, theme["text"])
        for p in t_paras:
            for r in p["runs"]:
                r["bold"] = True
        shapes.append(_text_box(sid, "Heading", 0.62, 0.42, 11.8, 0.96, t_paras, pad_x=0.02))
        sid += 1
        shapes.append(_sp_shape(sid, "TitleRule", 0.64, 1.34, 1.35, 0.055, accent))
        sid += 1
        cols = slide.get("columns")
        if not isinstance(cols, list) or len(cols) < 2:
            bullets_all = slide.get("bullets", [])
            half = max(1, len(bullets_all) // 2)
            cols = [
                {"heading": "Overview", "bullets": bullets_all[:half]},
                {"heading": "Key Details", "bullets": bullets_all[half:] or bullets_all},
            ]
        for ci, col in enumerate(cols[:2]):
            cx = 0.64 + ci * 6.14
            cw = 5.92
            ch = 5.36
            shapes.append(_card(sid, f"Card{ci}", cx, 1.58, cw, ch, theme))
            sid += 1
            col_accent = accent if ci == 0 else accent2
            shapes.append(_sp_shape(sid, f"ColTopBar{ci}", cx + 0.16, 1.64, cw - 0.32, 0.06, col_accent))
            sid += 1
            heading = str(col.get("heading", f"Column {ci + 1}"))
            shapes.append(
                _text_box(
                    sid,
                    f"ColHead{ci}",
                    cx + 0.20,
                    1.78,
                    cw - 0.40,
                    0.50,
                    [{"runs": _split_rich(heading, 17.5, col_accent, bold=True)}],
                    pad_x=0.02,
                )
            )
            sid += 1
            items = [str(b) for b in col.get("bullets", col.get("items", [])) if str(b).strip()]
            if items:
                paras, clamped = _fit_paragraphs(
                    items,
                    cw - 0.45,
                    4.45,
                    14.5,
                    10.5,
                    theme["text"],
                    bullet=True,
                    bullet_color=col_accent,
                    rich_lead=True,
                    bold_color=theme["text"],
                )
                if clamped:
                    warnings.append(f"slide {idx + 1} col {ci + 1}: text clamped")
                shapes.append(
                    _text_box(sid, f"ColBody{ci}", cx + 0.20, 2.38, cw - 0.36, 4.42, paras)
                )
                sid += 1

    elif layout == "stats":
        t_paras, _ = _fit_paragraphs([title or "Key Metrics"], 11.7, 0.95, 28.0, 20.0, theme["text"])
        for p in t_paras:
            for r in p["runs"]:
                r["bold"] = True
        shapes.append(_text_box(sid, "Heading", 0.62, 0.42, 11.8, 0.96, t_paras, pad_x=0.02))
        sid += 1
        shapes.append(_sp_shape(sid, "TitleRule", 0.64, 1.34, 1.35, 0.055, accent))
        sid += 1
        metrics = slide.get("metrics") or slide.get("stats") or []
        if isinstance(metrics, dict):
            metrics = [{"value": str(v), "label": str(k)} for k, v in metrics.items()]
        metrics = metrics[:4]
        n = max(1, len(metrics))
        gap = 0.28
        cw = (12.05 - gap * (n - 1)) / n
        for mi, m in enumerate(metrics):
            mx = 0.64 + mi * (cw + gap)
            m_accent = accent if mi % 2 == 0 else accent2
            shapes.append(_card(sid, f"StatCard{mi}", mx, 1.62, cw, 3.75, theme))
            sid += 1
            shapes.append(_sp_shape(sid, f"StatBar{mi}", mx + 0.16, 1.68, cw - 0.32, 0.06, m_accent))
            sid += 1
            val = str(m.get("value", ""))
            lbl = str(m.get("label", ""))
            unit = str(m.get("unit", ""))
            delta = str(m.get("delta", ""))
            caption = str(m.get("caption") or m.get("note") or m.get("detail") or "").strip()
            v_paras, _ = _fit_paragraphs([val], cw - 0.34, 1.25, 40.0, 24.0, m_accent)
            for p in v_paras:
                for r in p["runs"]:
                    r["bold"] = True
            shapes.append(_text_box(sid, f"StatVal{mi}", mx + 0.16, 1.95, cw - 0.28, 1.35, v_paras, valign="ctr"))
            sid += 1
            sub_bits = [u for u in (unit, delta) if u]
            if sub_bits:
                shapes.append(
                    _text_box(
                        sid,
                        f"StatUnit{mi}",
                        mx + 0.16,
                        3.28,
                        cw - 0.28,
                        0.40,
                        [{"runs": _split_rich(" · ".join(sub_bits), 12.5, accent2, bold=True)}],
                    )
                )
                sid += 1
            lbl_h = 0.58 if caption else 1.38
            l_paras, _ = _fit_paragraphs([lbl], cw - 0.34, lbl_h, 14.5, 11.0, theme["text"])
            for p in l_paras:
                for r in p["runs"]:
                    r["bold"] = True
            shapes.append(_text_box(sid, f"StatLbl{mi}", mx + 0.16, 3.72 if caption else 3.80, cw - 0.28, lbl_h, l_paras))
            sid += 1
            if caption:
                c_paras, _ = _fit_paragraphs([caption], cw - 0.34, 0.88, 11.5, 9.8, theme["muted"])
                shapes.append(_text_box(sid, f"StatCap{mi}", mx + 0.16, 4.34, cw - 0.28, 0.90, c_paras))
                sid += 1
        takeaway = str(slide.get("takeaway", "")).strip()
        if takeaway:
            shapes.append(_card(sid, "TakeawayCard", 0.64, 5.62, 12.05, 0.92, theme, fill=theme["card_alt"]))
            sid += 1
            shapes.append(_sp_shape(sid, "TakeawayBar", 0.64, 5.62, 0.10, 0.92, accent))
            sid += 1
            shapes.append(
                _text_box(
                    sid,
                    "Takeaway",
                    0.88,
                    5.62,
                    11.6,
                    0.92,
                    [{"runs": _split_rich(takeaway, 14.5, theme["text"], bold=True)}],
                    valign="ctr",
                )
            )
            sid += 1

    elif layout in ("timeline", "process", "flow"):
        t_paras, _ = _fit_paragraphs([title or "Roadmap"], 11.7, 0.95, 28.0, 20.0, theme["text"])
        for p in t_paras:
            for r in p["runs"]:
                r["bold"] = True
        shapes.append(_text_box(sid, "Heading", 0.62, 0.42, 11.8, 0.96, t_paras, pad_x=0.02))
        sid += 1
        shapes.append(_sp_shape(sid, "TitleRule", 0.64, 1.34, 1.35, 0.055, accent))
        sid += 1
        raw_steps = slide.get("steps") or slide.get("milestones") or slide.get("items") or []
        steps: list[dict] = []
        for st in raw_steps[:5]:
            if isinstance(st, dict):
                steps.append(st)
            else:
                steps.append({"title": str(st), "text": ""})
        if not steps:
            steps = [{"title": "01", "text": title or "Step"}]
        n = len(steps)
        area_x, track_y, area_w = 0.68, 2.22, 11.98
        if layout == "timeline":
            shapes.append(_sp_shape(sid, "TimelineTrack", area_x + 0.5, track_y - 0.025, area_w - 1.0, 0.05, theme["border"]))
            sid += 1
        gap = 0.22
        cw = (area_w - gap * (n - 1)) / n
        for si, st in enumerate(steps):
            sx = area_x + si * (cw + gap)
            col_acc = accent if si % 2 == 0 else accent2
            if layout == "timeline":
                shapes.append(_sp_shape(sid, f"MilestoneNode{si}", sx + cw / 2 - 0.24, track_y - 0.24, 0.48, 0.48, col_acc, prst="ellipse"))
                sid += 1
                shapes.append(
                    _text_box(
                        sid,
                        f"MilestoneIdx{si}",
                        sx + cw / 2 - 0.24,
                        track_y - 0.24,
                        0.48,
                        0.48,
                        [{"runs": _split_rich(str(si + 1), 13, theme["header_fg"], bold=True), "align": "ctr"}],
                        valign="ctr",
                        pad_x=0.0,
                        pad_y=0.0,
                    )
                )
                sid += 1
            else:
                shapes.append(_card(sid, f"FlowCard{si}", sx, 1.72, cw, 4.35, theme))
                sid += 1
                shapes.append(_sp_shape(sid, f"FlowHead{si}", sx, 1.72, cw, 0.44, col_acc, prst="roundRect", radius=0.25))
                sid += 1
                shapes.append(
                    _text_box(
                        sid,
                        f"FlowNum{si}",
                        sx + 0.10,
                        1.72,
                        cw - 0.20,
                        0.44,
                        [{"runs": _split_rich(f"STEP {si + 1:02d}", 11.5, theme["header_fg"], bold=True)}],
                        valign="ctr",
                    )
                )
                sid += 1
            if layout == "timeline":
                shapes.append(_card(sid, f"TimelineCard{si}", sx, 2.68, cw, 3.55, theme))
                sid += 1
            phase = str(st.get("phase") or st.get("date") or "")
            head = str(st.get("title") or st.get("heading") or f"Step {si + 1}")
            body = str(st.get("text") or st.get("body") or "")
            ty = 4.18 if layout != "timeline" else 2.86
            if phase and layout == "timeline":
                shapes.append(
                    _text_box(
                        sid,
                        f"Phase{si}",
                        sx + 0.16,
                        ty,
                        cw - 0.32,
                        0.34,
                        [{"runs": _split_rich(phase, 11.5, col_acc, bold=True)}],
                    )
                )
                sid += 1
                ty += 0.38
            h_paras, _ = _fit_paragraphs([head], cw - 0.28, 0.72, 16.0, 12.0, theme["text"])
            for p in h_paras:
                for r in p["runs"]:
                    r["bold"] = True
            shapes.append(_text_box(sid, f"StepHead{si}", sx + 0.14, ty, cw - 0.26, 0.72, h_paras))
            sid += 1
            if body:
                b_paras, _ = _fit_paragraphs([body], cw - 0.28, 1.55 if layout == "timeline" else 1.45, 12.5, 10.0, theme["muted"])
                shapes.append(_text_box(sid, f"StepBody{si}", sx + 0.14, ty + 0.80, cw - 0.26, 1.62 if layout == "timeline" else 1.48, b_paras))
                sid += 1

    elif layout == "comparison":
        t_paras, _ = _fit_paragraphs([title or "Comparison"], 11.7, 0.95, 28.0, 20.0, theme["text"])
        for p in t_paras:
            for r in p["runs"]:
                r["bold"] = True
        shapes.append(_text_box(sid, "Heading", 0.62, 0.42, 11.8, 0.96, t_paras, pad_x=0.02))
        sid += 1
        shapes.append(_sp_shape(sid, "TitleRule", 0.64, 1.34, 1.35, 0.055, accent))
        sid += 1
        sides = slide.get("sides") or slide.get("columns") or [
            {"heading": str(slide.get("left_title", "Current")), "bullets": slide.get("left", [])},
            {"heading": str(slide.get("right_title", "Proposed")), "bullets": slide.get("right", [])},
        ]
        for ci, side in enumerate(sides[:2]):
            cx = 0.64 + ci * 6.14
            cw = 5.92
            ch = 5.36
            col_acc = theme["error"] if ci == 0 else theme["success"]
            shapes.append(_card(sid, f"CompCard{ci}", cx, 1.58, cw, ch, theme))
            sid += 1
            shapes.append(_sp_shape(sid, f"CompHeader{ci}", cx, 1.58, cw, 0.46, col_acc, prst="roundRect", radius=0.2))
            sid += 1
            head = str(side.get("heading", "Option A" if ci == 0 else "Option B"))
            shapes.append(
                _text_box(
                    sid,
                    f"CompHead{ci}",
                    cx + 0.18,
                    1.58,
                    cw - 0.36,
                    0.46,
                    [{"runs": _split_rich(head, 15.5, theme["header_fg"], bold=True)}],
                    valign="ctr",
                )
            )
            sid += 1
            items = [str(b) for b in side.get("bullets", side.get("items", [])) if str(b).strip()]
            if items:
                paras, _ = _fit_paragraphs(
                    items,
                    cw - 0.45,
                    4.55,
                    14.5,
                    10.5,
                    theme["text"],
                    bullet=True,
                    bullet_color=col_acc,
                    rich_lead=True,
                    bold_color=theme["text"],
                )
                shapes.append(_text_box(sid, f"CompBody{ci}", cx + 0.20, 2.22, cw - 0.36, 4.58, paras))
                sid += 1

    elif layout == "chart":
        t_paras, _ = _fit_paragraphs([title or "Data Chart"], 11.7, 0.95, 28.0, 20.0, theme["text"])
        for p in t_paras:
            for r in p["runs"]:
                r["bold"] = True
        shapes.append(_text_box(sid, "Heading", 0.62, 0.42, 11.8, 0.96, t_paras, pad_x=0.02))
        sid += 1
        shapes.append(_sp_shape(sid, "TitleRule", 0.64, 1.34, 1.35, 0.055, accent))
        sid += 1
        bars = _normalize_bars(slide.get("bars") or slide.get("series") or slide.get("data") or [])
        if not bars:
            bars = [{"label": "Alpha", "value": 40}, {"label": "Beta", "value": 65}, {"label": "Gamma", "value": 85}]
        chart_type = str(slide.get("chart_type", "bar")).lower()
        chart_png = _render_chart_png(bars, theme, chart_type=chart_type)
        media_registry[f"__inline_chart_{idx}"] = (f"chart{idx + 1}.png", chart_png)
        rid_chart = add_media(f"__inline_chart_{idx}", chart_png)

        # Left chart container + embedded chart image
        shapes.append(_card(sid, "ChartCard", 0.64, 1.58, 8.15, 5.36, theme))
        sid += 1
        shapes.append(_picture(sid, "ChartImage", rid_chart, 0.84, 1.78, 7.75, 4.96))
        sid += 1

        # Right insights column
        insights = slide.get("insights") or slide.get("bullets") or []
        shapes.append(_card(sid, "InsightsCard", 8.98, 1.58, 3.72, 5.36, theme, fill=theme["card_alt"]))
        sid += 1
        shapes.append(
            _text_box(
                sid,
                "InsightsHead",
                9.16,
                1.76,
                3.38,
                0.46,
                [{"runs": _split_rich(str(slide.get("insights_title", "Key Insights")), 16, accent, bold=True)}],
                pad_x=0.02,
            )
        )
        sid += 1
        if insights:
            paras, _ = _fit_paragraphs(
                [str(x) for x in insights[:4]],
                3.22,
                4.25,
                13.5,
                10.5,
                theme["text"],
                bullet=True,
                bullet_color=accent2,
                rich_lead=True,
                bold_color=theme["text"],
            )
            shapes.append(_text_box(sid, "InsightsBody", 9.14, 2.34, 3.42, 4.35, paras))
            sid += 1

    elif layout == "quote":
        shapes.append(_card(sid, "QuoteCard", 0.95, 1.35, 11.42, 4.85, theme, fill=theme["card_alt"]))
        sid += 1
        shapes.append(_sp_shape(sid, "QuoteBar", 0.95, 1.35, 0.12, 4.85, accent))
        sid += 1
        shapes.append(
            _text_box(
                sid,
                "QuoteMark",
                1.25,
                1.50,
                1.2,
                1.1,
                [{"runs": [{"text": "“", "size": 72, "bold": True, "color": accent}]}],
                pad_x=0.0,
                pad_y=0.0,
            )
        )
        sid += 1
        q_text = str(slide.get("quote") or slide.get("text") or title or "Clear thinking turns complex systems into simple steps.")
        q_paras, _ = _fit_paragraphs([q_text], 10.4, 2.75, 26.0, 18.0, theme["text"])
        for p in q_paras:
            for r in p["runs"]:
                r["italic"] = True
        shapes.append(_text_box(sid, "QuoteText", 1.35, 2.38, 10.4, 2.80, q_paras))
        sid += 1
        attrib = str(slide.get("author") or slide.get("attribution") or subtitle or "")
        if attrib:
            shapes.append(
                _text_box(
                    sid,
                    "QuoteAuthor",
                    1.35,
                    5.28,
                    10.4,
                    0.55,
                    [{"runs": _split_rich(f"◆  {attrib}", 14.5, accent2, bold=True)}],
                    pad_x=0.02,
                )
            )
            sid += 1

    elif layout == "table":
        t_paras, _ = _fit_paragraphs([title or "Data Table"], 11.7, 0.88, 27.0, 20.0, theme["text"])
        for p in t_paras:
            for r in p["runs"]:
                r["bold"] = True
        shapes.append(_text_box(sid, "Heading", 0.62, 0.40, 11.8, 0.92, t_paras, pad_x=0.02))
        sid += 1
        shapes.append(_sp_shape(sid, "TitleRule", 0.64, 1.30, 1.35, 0.05, accent))
        sid += 1
        headers = [str(h) for h in slide.get("headers", [])]
        rows = [[str(c) for c in r] for r in slide.get("rows", [])]
        shapes.append(_table_frame(sid, "DataTable", 0.64, 1.54, 12.05, 5.10, headers, rows, theme))
        sid += 1

    elif layout == "code":
        t_paras, _ = _fit_paragraphs([title or "Code Example"], 11.7, 0.88, 27.0, 20.0, theme["text"])
        for p in t_paras:
            for r in p["runs"]:
                r["bold"] = True
        shapes.append(_text_box(sid, "Heading", 0.62, 0.40, 11.8, 0.92, t_paras, pad_x=0.02))
        sid += 1
        shapes.append(_sp_shape(sid, "TitleRule", 0.64, 1.30, 1.35, 0.05, accent))
        sid += 1
        shapes.append(_card(sid, "CodePanel", 0.64, 1.50, 12.05, 5.22, theme, fill=theme["code_bg"], border=theme["border"]))
        sid += 1
        # IDE titlebar dots
        for di, dot_c in enumerate(("E0655A", "E5B454", "56B870")):
            shapes.append(_sp_shape(sid, f"IdeDot{di}", 0.86 + di * 0.24, 1.72, 0.15, 0.15, dot_c, prst="ellipse"))
            sid += 1
        lang = str(slide.get("filename") or slide.get("language") or "code")
        shapes.append(
            _text_box(
                sid,
                "IdeTitle",
                1.68,
                1.63,
                4.0,
                0.32,
                [{"runs": [{"text": lang, "size": 10.5, "color": theme["muted"], "mono": True}]}],
                pad_x=0.02,
                pad_y=0.0,
            )
        )
        sid += 1
        code = str(slide.get("code", "")).strip()
        lines = code.splitlines()[:22] or [""]
        code_paras = []
        for ln in lines:
            col = "7C8B9E" if ln.strip().startswith("#") else "E6EDF3"
            code_paras.append(
                {
                    "runs": [{"text": ln if ln else " ", "size": 12.0, "color": col, "mono": True}],
                    "line_spacing": 1.18,
                    "space_after": 1.5,
                }
            )
        shapes.append(_text_box(sid, "CodeBox", 0.86, 2.02, 11.60, 4.52, code_paras, pad_x=0.04, pad_y=0.02))
        sid += 1

    elif layout in ("image", "image_split"):
        t_paras, _ = _fit_paragraphs([title or "Visual"], 11.7, 0.95, 28.0, 20.0, theme["text"])
        for p in t_paras:
            for r in p["runs"]:
                r["bold"] = True
        shapes.append(_text_box(sid, "Heading", 0.62, 0.42, 11.8, 0.96, t_paras, pad_x=0.02))
        sid += 1
        shapes.append(_sp_shape(sid, "TitleRule", 0.64, 1.34, 1.35, 0.055, accent))
        sid += 1
        img_path = str(slide.get("image") or slide.get("path") or "")
        if img_path and os.path.exists(img_path):
            with open(img_path, "rb") as f:
                img_bytes = f.read()
            rid_img = add_media(img_path, img_bytes)
        else:
            warnings.append(f"slide {idx + 1}: image not found ({img_path!r}), generated placeholder frame")
            placeholder = _gradient_png_bytes(theme["card"], theme["card_alt"])
            media_registry[f"__placeholder_{idx}"] = ("placeholder.png", placeholder)
            rid_img = add_media(f"__placeholder_{idx}", placeholder)

        if layout == "image_split":
            shapes.append(_card(sid, "ImgCard", 0.64, 1.58, 7.25, 5.36, theme))
            sid += 1
            shapes.append(_picture(sid, "MainImage", rid_img, 0.78, 1.72, 6.97, 4.34))
            sid += 1
            cap = str(slide.get("caption") or subtitle or "")
            if cap:
                shapes.append(
                    _text_box(
                        sid,
                        "Caption",
                        0.80,
                        6.16,
                        6.9,
                        0.60,
                        [{"runs": _split_rich(cap, 11.5, theme["muted"])}],
                    )
                )
                sid += 1
            bullets = [str(b) for b in (slide.get("bullets") or slide.get("insights") or [])]
            shapes.append(_card(sid, "SideCard", 8.08, 1.58, 4.62, 5.36, theme, fill=theme["card_alt"]))
            sid += 1
            if bullets:
                paras, _ = _fit_paragraphs(
                    bullets[:4],
                    4.10,
                    4.55,
                    14.5,
                    10.5,
                    theme["text"],
                    bullet=True,
                    bullet_color=accent,
                    rich_lead=True,
                    bold_color=theme["text"],
                )
                shapes.append(_text_box(sid, "SideBullets", 8.26, 1.82, 4.26, 4.80, paras))
                sid += 1
        else:
            shapes.append(_card(sid, "ImgCard", 0.64, 1.58, 12.05, 4.90, theme))
            sid += 1
            shapes.append(_picture(sid, "MainImage", rid_img, 0.78, 1.72, 11.77, 4.62))
            sid += 1
            cap = str(slide.get("caption") or subtitle or "")
            if cap:
                shapes.append(
                    _text_box(
                        sid,
                        "Caption",
                        0.68,
                        6.54,
                        11.8,
                        0.42,
                        [{"runs": _split_rich(cap, 12.0, theme["muted"]), "align": "ctr"}],
                    )
                )
                sid += 1

    else:
        # Fallback generic card
        t_paras, _ = _fit_paragraphs([title or "Slide"], 11.8, 1.05, 28.0, 20.0, theme["text"])
        for p in t_paras:
            for r in p["runs"]:
                r["bold"] = True
        shapes.append(_text_box(sid, "Heading", 0.62, 0.42, 11.8, 0.96, t_paras, pad_x=0.02))
        sid += 1
        shapes.append(_sp_shape(sid, "TitleRule", 0.64, 1.34, 1.35, 0.055, accent))
        sid += 1

    xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
        'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
        f'<p:cSld>{_slide_bg(theme["bg"], bg_rel_id)}<p:spTree>'
        '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
        '<p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/>'
        '<a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>'
        f"{''.join(shapes)}"
        "</p:spTree></p:cSld>"
        '<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>'
        "</p:sld>"
    )
    return xml, warnings, slide_rels


def _minimal_theme_xml() -> str:
    return (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Vexo">'
        "<a:themeElements>"
        '<a:clrScheme name="Vexo">'
        '<a:dk1><a:srgbClr val="0B1220"/></a:dk1>'
        '<a:lt1><a:srgbClr val="FFFFFF"/></a:lt1>'
        '<a:dk2><a:srgbClr val="1E293B"/></a:dk2>'
        '<a:lt2><a:srgbClr val="F8FAFC"/></a:lt2>'
        '<a:accent1><a:srgbClr val="38BDF8"/></a:accent1>'
        '<a:accent2><a:srgbClr val="22D3EE"/></a:accent2>'
        '<a:accent3><a:srgbClr val="22C55E"/></a:accent3>'
        '<a:accent4><a:srgbClr val="F59E0B"/></a:accent4>'
        '<a:accent5><a:srgbClr val="EF4444"/></a:accent5>'
        '<a:accent6><a:srgbClr val="8B5CF6"/></a:accent6>'
        '<a:hlink><a:srgbClr val="38BDF8"/></a:hlink>'
        '<a:folHlink><a:srgbClr val="8B5CF6"/></a:folHlink>'
        "</a:clrScheme>"
        '<a:fontScheme name="Vexo">'
        '<a:majorFont><a:latin typeface="Liberation Sans"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont>'
        '<a:minorFont><a:latin typeface="Liberation Sans"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont>'
        "</a:fontScheme>"
        '<a:fmtScheme name="Vexo">'
        '<a:fillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
        '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
        '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:fillStyleLst>'
        '<a:lnStyleLst><a:ln w="6350"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>'
        '<a:ln w="12700"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>'
        '<a:ln w="19050"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln></a:lnStyleLst>'
        '<a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle>'
        '<a:effectStyle><a:effectLst/></a:effectStyle>'
        '<a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst>'
        '<a:bgFillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
        '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
        '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:bgFillStyleLst>'
        "</a:fmtScheme>"
        "</a:themeElements>"
        "</a:theme>"
    )


def _slide_master_xml() -> str:
    return (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<p:sldMaster xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
        'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
        '<p:cSld><p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg>'
        "<p:spTree>"
        '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
        '<p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/>'
        '<a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>'
        "</p:spTree></p:cSld>"
        '<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" '
        'accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" '
        'hlink="hlink" folHlink="folHlink"/>'
        '<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst>'
        "</p:sldMaster>"
    )


def _slide_layout_xml() -> str:
    return (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<p:sldLayout xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
        'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" '
        'type="blank" preserve="1">'
        '<p:cSld name="Blank"><p:spTree>'
        '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
        '<p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/>'
        '<a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>'
        "</p:spTree></p:cSld>"
        '<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>'
        "</p:sldLayout>"
    )


def build_deck(spec: dict, out_path: str) -> dict:
    slides = spec.get("slides") or []
    if not isinstance(slides, list) or not slides:
        return {"ok": False, "error": "spec.slides must be a non-empty list"}
    theme_name = str(spec.get("theme", "midnight")).lower()
    theme = THEMES.get(theme_name, THEMES["midnight"])
    deck_title = str(spec.get("title", "Presentation"))
    total = len(slides)
    all_warnings: list[str] = []
    slide_xmls: list[str] = []
    slide_rel_xmls: list[list[tuple[str, str]]] = []
    media_registry: dict[str, tuple[str, bytes]] = {}
    base_dir = os.path.dirname(os.path.abspath(out_path)) or "."

    for i, s in enumerate(slides):
        if not isinstance(s, dict):
            return {"ok": False, "error": f"slide {i + 1} must be a JSON object"}
        xml, warns, rels = _build_slide_xml(s, i, total, deck_title, theme, media_registry, base_dir)
        slide_xmls.append(xml)
        slide_rel_xmls.append(rels)
        all_warnings.extend(warns)

    os.makedirs(base_dir, exist_ok=True)
    grad_bytes = _gradient_png_bytes(theme["bg_top"], theme["bg_bot"])

    slide_overrides = "".join(
        f'<Override PartName="/ppt/slides/slide{i + 1}.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>'
        for i in range(total)
    )
    content_types = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Default Extension="png" ContentType="image/png"/>'
        '<Default Extension="jpg" ContentType="image/jpeg"/>'
        '<Default Extension="jpeg" ContentType="image/jpeg"/>'
        '<Override PartName="/ppt/presentation.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>'
        '<Override PartName="/ppt/slideMasters/slideMaster1.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"/>'
        '<Override PartName="/ppt/slideLayouts/slideLayout1.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"/>'
        '<Override PartName="/ppt/theme/theme1.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>'
        f"{slide_overrides}"
        "</Types>"
    )
    root_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" '
        'Target="ppt/presentation.xml"/>'
        "</Relationships>"
    )
    sld_ids = "".join(
        f'<p:sldId id="{255 + i + 1}" r:id="rId{i + 1}"/>' for i in range(total)
    )
    pres_xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<p:presentation xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
        'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
        '<p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rIdMaster"/></p:sldMasterIdLst>'
        f"<p:sldIdLst>{sld_ids}</p:sldIdLst>"
        f'<p:sldSz cx="{SLIDE_W_EMU}" cy="{SLIDE_H_EMU}" type="screen16x9"/>'
        '<p:notesSz cx="6858000" cy="9144000"/>'
        "</p:presentation>"
    )
    pres_rels_items = [
        f'<Relationship Id="rId{i + 1}" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" '
        f'Target="slides/slide{i + 1}.xml"/>'
        for i in range(total)
    ]
    pres_rels_items.append(
        '<Relationship Id="rIdMaster" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" '
        'Target="slideMasters/slideMaster1.xml"/>'
    )
    pres_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        f"{''.join(pres_rels_items)}</Relationships>"
    )
    master_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" '
        'Target="../slideLayouts/slideLayout1.xml"/>'
        '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" '
        'Target="../theme/theme1.xml"/>'
        "</Relationships>"
    )
    layout_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" '
        'Target="../slideMasters/slideMaster1.xml"/>'
        "</Relationships>"
    )

    with zipfile.ZipFile(out_path, "w", zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("[Content_Types].xml", content_types)
        zf.writestr("_rels/.rels", root_rels)
        zf.writestr("ppt/presentation.xml", pres_xml)
        zf.writestr("ppt/_rels/presentation.xml.rels", pres_rels)
        zf.writestr("ppt/slideMasters/slideMaster1.xml", _slide_master_xml())
        zf.writestr("ppt/slideMasters/_rels/slideMaster1.xml.rels", master_rels)
        zf.writestr("ppt/slideLayouts/slideLayout1.xml", _slide_layout_xml())
        zf.writestr("ppt/slideLayouts/_rels/slideLayout1.xml.rels", layout_rels)
        zf.writestr("ppt/theme/theme1.xml", _minimal_theme_xml())
        zf.writestr("ppt/media/bg_gradient.png", grad_bytes)
        for key, (fname, data) in media_registry.items():
            zf.writestr(f"ppt/media/{fname}", data)
        for i, xml in enumerate(slide_xmls):
            zf.writestr(f"ppt/slides/slide{i + 1}.xml", xml)
            rel_items = [
                '<Relationship Id="rIdLayout" '
                'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" '
                'Target="../slideLayouts/slideLayout1.xml"/>'
            ]
            for rid, target in slide_rel_xmls[i]:
                rel_items.append(
                    f'<Relationship Id="{rid}" '
                    'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" '
                    f'Target="{target}"/>'
                )
            rels_xml = (
                '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                f"{''.join(rel_items)}</Relationships>"
            )
            zf.writestr(f"ppt/slides/_rels/slide{i + 1}.xml.rels", rels_xml)

    return {
        "ok": True,
        "path": out_path,
        "slides": total,
        "theme": theme_name,
        "layouts_used": [str(s.get("layout", "cards")) for s in slides if isinstance(s, dict)],
        "preflight_warnings": all_warnings,
    }


def _office_to_pdf_and_pngs(office_file: str, out_dir: str, dpi: int = 130) -> tuple[list[str], str | None]:
    soffice = shutil.which("soffice") or shutil.which("libreoffice")
    if not soffice:
        return [], "soffice not installed; skipped PDF/PNG render"
    profile = tempfile.mkdtemp(prefix="vexo-lo-prof-")
    try:
        proc = subprocess.run(
            [
                soffice,
                "--headless",
                "--norestore",
                f"-env:UserInstallation=file://{profile}",
                "--convert-to",
                "pdf",
                "--outdir",
                out_dir,
                office_file,
            ],
            capture_output=True,
            text=True,
            timeout=60,
        )
        if proc.returncode != 0:
            return [], f"soffice failed: {(proc.stderr or proc.stdout).strip()[:160]}"
    except subprocess.TimeoutExpired:
        return [], "soffice timed out after 60s"
    finally:
        shutil.rmtree(profile, ignore_errors=True)

    stem = os.path.splitext(os.path.basename(office_file))[0]
    pdf_path = os.path.join(out_dir, f"{stem}.pdf")
    if not os.path.exists(pdf_path):
        return [], "soffice produced no PDF"

    pdftoppm = shutil.which("pdftoppm")
    if not pdftoppm:
        return [], None
    prefix = os.path.join(out_dir, "page")
    subprocess.run(
        [pdftoppm, "-png", "-r", str(dpi), pdf_path, prefix],
        capture_output=True,
        text=True,
        timeout=45,
    )
    pages = sorted(
        os.path.join(out_dir, f)
        for f in os.listdir(out_dir)
        if f.startswith("page") and f.endswith(".png")
    )
    return pages, None


def _make_contact_sheet(page_paths: list[str], out_path: str, cols: int = 2) -> str | None:
    try:
        from PIL import Image, ImageDraw
    except Exception:
        return None
    if not page_paths:
        return None
    thumbs = []
    for p in page_paths[:12]:
        try:
            im = Image.open(p).convert("RGB")
            im.thumbnail((640, 360))
            thumbs.append(im)
        except Exception:
            continue
    if not thumbs:
        return None
    cols = min(cols, len(thumbs))
    rows = math.ceil(len(thumbs) / cols)
    cw, ch = 640, 360
    pad = 16
    sheet = Image.new("RGB", (cols * cw + (cols + 1) * pad, rows * ch + (rows + 1) * pad), (15, 23, 42))
    draw = ImageDraw.Draw(sheet)
    for idx, im in enumerate(thumbs):
        r, c = divmod(idx, cols)
        x = pad + c * (cw + pad)
        y = pad + r * (ch + pad)
        sheet.paste(im, (x + (cw - im.width) // 2, y + (ch - im.height) // 2))
        draw.rectangle([x, y, x + cw, y + ch], outline=(56, 189, 248), width=2)
        draw.text((x + 8, y + 6), f"Slide {idx + 1}", fill=(248, 250, 252))
    sheet.save(out_path)
    return out_path


def _shape_boxes(root: ET.Element) -> list[dict]:
    ns_a = "{http://schemas.openxmlformats.org/drawingml/2006/main}"
    ns_p = "{http://schemas.openxmlformats.org/presentationml/2006/main}"
    boxes = []
    for sp in root.iter():
        tag = sp.tag
        if tag not in (f"{ns_p}sp", f"{ns_p}graphicFrame"):
            continue
        name = ""
        for c in sp.iter():
            if c.tag == f"{ns_p}cNvPr":
                name = c.attrib.get("name", "")
                break
        off = None
        ext = None
        for child in sp.iter():
            if child.tag == f"{ns_a}off" and off is None:
                off = (int(child.attrib.get("x", "0")), int(child.attrib.get("y", "0")))
            elif child.tag == f"{ns_a}ext" and ext is None:
                ext = (int(child.attrib.get("cx", "0")), int(child.attrib.get("cy", "0")))
        if not off or not ext:
            continue
        text = "".join(t.text or "" for t in sp.iter(f"{ns_a}t")).strip()
        is_graphic = tag == f"{ns_p}graphicFrame"
        boxes.append(
            {
                "name": name,
                "x": off[0],
                "y": off[1],
                "w": ext[0],
                "h": ext[1],
                "text": text,
                "is_text": bool(text) or is_graphic,
                "is_graphic": is_graphic,
            }
        )
    return boxes


def verify_deck(pptx_path: str, render_dir: str | None = None) -> dict:
    errors: list[str] = []
    warnings: list[str] = []
    slide_metrics: list[dict] = []
    contact_sheet = None

    if not os.path.exists(pptx_path):
        return {"ok": False, "errors": [f"file not found: {pptx_path}"], "warnings": [], "slide_count": 0}

    try:
        zf = zipfile.ZipFile(pptx_path, "r")
    except Exception as exc:
        return {"ok": False, "errors": [f"invalid pptx archive: {exc}"], "warnings": [], "slide_count": 0}

    with zf:
        slide_names = sorted(
            [n for n in zf.namelist() if re.match(r"^ppt/slides/slide\d+\.xml$", n)],
            key=lambda s: int(re.search(r"(\d+)", os.path.basename(s)).group(1)),
        )
        if not slide_names:
            errors.append("no slides found inside pptx")
        margin_emu = _emu(0.22)
        all_texts: list[str] = []

        for idx, name in enumerate(slide_names):
            raw_xml = zf.read(name).decode("utf-8", errors="replace")
            try:
                root = ET.fromstring(raw_xml)
            except Exception as exc:
                errors.append(f"slide {idx + 1}: invalid XML ({exc})")
                continue
            boxes = _shape_boxes(root)
            text_boxes = [b for b in boxes if b["is_text"]]
            for b in boxes:
                if b["text"]:
                    all_texts.append(b["text"])
            for b in text_boxes:
                if b["x"] < margin_emu // 2:
                    errors.append(f"slide {idx + 1} '{b['name']}': left margin < 0.11in")
                if b["x"] + b["w"] > SLIDE_W_EMU - margin_emu // 2:
                    errors.append(f"slide {idx + 1} '{b['name']}': right margin clipped")
                if b["y"] < 0:
                    errors.append(f"slide {idx + 1} '{b['name']}': negative Y coordinate")
                if b["y"] + b["h"] > SLIDE_H_EMU + 5000:
                    errors.append(f"slide {idx + 1} '{b['name']}': bottom clipped")
            for i in range(len(text_boxes)):
                for j in range(i + 1, len(text_boxes)):
                    a, b = text_boxes[i], text_boxes[j]
                    ix = max(0, min(a["x"] + a["w"], b["x"] + b["w"]) - max(a["x"], b["x"]))
                    iy = max(0, min(a["y"] + a["h"], b["y"] + b["h"]) - max(a["y"], b["y"]))
                    if ix > 0 and iy > 0:
                        inter = ix * iy
                        min_area = max(1, min(a["w"] * a["h"], b["w"] * b["h"]))
                        if inter / min_area > 0.08:
                            errors.append(
                                f"slide {idx + 1}: text box overlap between '{a['name']}' and '{b['name']}' ({inter / min_area:.0%})"
                            )

        joined = " ".join(all_texts)
        for leak in ("TODO", "Lorem ipsum", "{{"):
            if leak in joined:
                errors.append(f"placeholder text leak detected: '{leak}'")

        # Visual variety advisory check
        if len(slide_names) >= 5:
            plain_bullets = sum(
                1
                for n in slide_names
                if 'name="CardBg0"' not in zf.read(n).decode("utf-8", errors="ignore")
                and 'name="MainTitle"' not in zf.read(n).decode("utf-8", errors="ignore")
            )
            if plain_bullets > len(slide_names) * 0.6:
                warnings.append("high share of dense cards/bullets; mix stats, chart, comparison, timeline layouts")

    if render_dir:
        os.makedirs(render_dir, exist_ok=True)
        pages, render_warn = _office_to_pdf_and_pngs(pptx_path, render_dir, dpi=130)
        if render_warn:
            warnings.append(render_warn)
        if pages:
            try:
                from PIL import Image

                for idx, p in enumerate(pages):
                    im = Image.open(p).convert("RGB")
                    w, h = im.size
                    small = im.resize((160, 90))
                    px = list(small.getdata())
                    # Compare against 4-corner average so a subtle top-to-bottom gradient is ignored.
                    bg_r = (px[0][0] + px[159][0] + px[-160][0] + px[-1][0]) // 4
                    bg_g = (px[0][1] + px[159][1] + px[-160][1] + px[-1][1]) // 4
                    bg_b = (px[0][2] + px[159][2] + px[-160][2] + px[-1][2]) // 4
                    non_bg = sum(
                        1
                        for r, g, b in px
                        if abs(r - bg_r) + abs(g - bg_g) + abs(b - bg_b) > 75
                    )
                    ratio = non_bg / max(1, len(px))
                    slide_metrics.append({"slide": idx + 1, "non_bg_ratio": round(ratio, 4), "size": [w, h]})
                    if ratio < 0.02:
                        errors.append(f"slide {idx + 1}: rendered nearly blank (non_bg_ratio={ratio:.3f})")
                    elif ratio > 0.72:
                        warnings.append(f"slide {idx + 1}: very dense content (non_bg_ratio={ratio:.3f})")
                contact_sheet = _make_contact_sheet(pages, os.path.join(render_dir, "contact_sheet.png"))
            except Exception as exc:
                warnings.append(f"pixel telemetry skipped: {exc}")

    return {
        "ok": len(errors) == 0,
        "slide_count": len(slide_names),
        "errors": errors,
        "warnings": warnings,
        "slide_metrics": slide_metrics,
        "contact_sheet": contact_sheet,
    }


def _cli() -> None:
    if len(sys.argv) < 3:
        print(json.dumps({"ok": False, "error": "usage: build <spec.json> <out.pptx> | verify <deck.pptx> [render_dir]"}))
        sys.exit(2)
    cmd = sys.argv[1]
    if cmd == "build":
        with open(sys.argv[2], "r", encoding="utf-8") as f:
            spec = json.load(f)
        res = build_deck(spec, sys.argv[3])
    elif cmd == "verify":
        res = verify_deck(sys.argv[2], sys.argv[3] if len(sys.argv) > 3 else None)
    else:
        res = {"ok": False, "error": f"unknown command: {cmd}"}
    print(json.dumps(res, ensure_ascii=False))
    sys.exit(0 if res.get("ok") else 1)


if __name__ == "__main__":
    _cli()
