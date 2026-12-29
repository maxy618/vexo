#!/usr/bin/env python3
"""Vexo Document Studio: pure-stdlib OOXML PPTX builder and deterministic verifier.

Works without python-pptx installed. Uses LibreOffice + pdftoppm + optional Pillow
for deterministic geometry, overlap, blank-slide, and pixel telemetry.
"""

from __future__ import annotations

import json
import math
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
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
        "card": "131D33",
        "card_alt": "182642",
        "border": "2A3F68",
        "text": "F1F5F9",
        "muted": "94A3B8",
        "accent": "38BDF8",
        "accent2": "22D3EE",
        "warn": "F59E0B",
        "code_bg": "070C18",
    },
    "executive": {
        "bg": "F8FAFC",
        "card": "FFFFFF",
        "card_alt": "F1F5F9",
        "border": "CBD5E1",
        "text": "0F172A",
        "muted": "475569",
        "accent": "1D4ED8",
        "accent2": "0EA5E9",
        "warn": "D97706",
        "code_bg": "0F172A",
    },
    "clean": {
        "bg": "FFFFFF",
        "card": "F8FAFC",
        "card_alt": "EFF6FF",
        "border": "E2E8F0",
        "text": "111827",
        "muted": "4B5563",
        "accent": "0F766E",
        "accent2": "0284C7",
        "warn": "B45309",
        "code_bg": "1E293B",
    },
    "slate": {
        "bg": "14171F",
        "card": "1E2431",
        "card_alt": "262E3F",
        "border": "3A455C",
        "text": "F3F4F6",
        "muted": "9CA3AF",
        "accent": "F97316",
        "accent2": "FB923C",
        "warn": "FACC15",
        "code_bg": "0D1017",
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


def _emu(inches: float) -> int:
    return int(round(inches * EMU_PER_INCH))


def _load_font(size_px: int):
    try:
        from PIL import ImageFont

        for path in FONT_CANDIDATES:
            if os.path.exists(path):
                try:
                    return ImageFont.truetype(path, size_px)
                except Exception:
                    continue
        return ImageFont.load_default()
    except Exception:
        return None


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
    return (
        "<p:sp>"
        f'<p:nvSpPr><p:cNvPr id="{shape_id}" name="{xml_escape(name)}"/>'
        '<p:cNvSpPr/><p:nvPr/></p:nvSpPr>'
        f"<p:spPr>{_xfrm(x, y, w, h)}<a:prstGeom prst=\"{prst}\"><a:avLst/></a:prstGeom>"
        f"{fill_xml}{ln_xml}</p:spPr>"
        "</p:sp>"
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
    pad_x: float = 0.05,
    pad_y: float = 0.03,
    fill_hex: str | None = None,
    border_hex: str | None = None,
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
        ppr = f'<a:pPr algn="{align}"/>'
        runs = para.get("runs")
        if runs is None:
            runs = [
                {
                    "text": para.get("text", ""),
                    "size": para.get("size", 18),
                    "bold": para.get("bold", False),
                    "color": para.get("color", "F1F5F9"),
                    "mono": para.get("mono", False),
                }
            ]
        r_xml = []
        for r in runs:
            sz = int(round(float(r.get("size", 18)) * 100))
            bold = ' b="1"' if r.get("bold") else ""
            color = r.get("color", "F1F5F9")
            font_face = "DejaVu Sans Mono" if r.get("mono") else "Liberation Sans"
            txt = xml_escape(str(r.get("text", "")))
            r_xml.append(
                f'<a:r><a:rPr lang="en-US" sz="{sz}"{bold} dirty="0">'
                f'<a:solidFill><a:srgbClr val="{color}"/></a:solidFill>'
                f'<a:latin typeface="{font_face}"/></a:rPr>'
                f"<a:t>{txt}</a:t></a:r>"
            )
        bullet_xml = ""
        if para.get("bullet"):
            bullet_xml = (
                '<a:pPr marL="228600" indent="-171450">'
                f'<a:buClr><a:srgbClr val="{para.get("bullet_color", "38BDF8")}"/></a:buClr>'
                '<a:buFont typeface="Arial"/><a:buChar char="•"/></a:pPr>'
            )
            ppr = bullet_xml
        p_xml.append(f"<a:p>{ppr}{''.join(r_xml)}</a:p>")

    return (
        "<p:sp>"
        f'<p:nvSpPr><p:cNvPr id="{shape_id}" name="{xml_escape(name)}"/>'
        '<p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr>'
        f"<p:spPr>{_xfrm(x, y, w, h)}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>"
        f"{fill_xml}{ln_xml}</p:spPr>"
        f'<p:txBody><a:bodyPr wrap="square" lIns="{_emu(pad_x)}" rIns="{_emu(pad_x)}" '
        f'tIns="{_emu(pad_y)}" bIns="{_emu(pad_y)}" anchor="{valign}"/>'
        f"<a:lstStyle/>{''.join(p_xml)}</p:txBody>"
        "</p:sp>"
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
    row_h = max(0.28, min(0.55, (h - 0.08) / nrows))
    col_w = (w - 0.04) / ncols
    grid = "".join(f'<a:gridCol w="{_emu(col_w)}"/>' for _ in range(ncols))
    tr_xml = []
    for ridx, row in enumerate(all_rows):
        is_hdr = headers and ridx == 0
        fill = theme["accent"] if is_hdr else (theme["card"] if ridx % 2 else theme["card_alt"])
        tc_xml = []
        for cidx in range(ncols):
            val = str(row[cidx]) if cidx < len(row) else ""
            cell_font = min(13, max(10, int(col_w * 16)))
            bold_attr = ' b="1"' if is_hdr else ""
            text_hex = "0B1220" if is_hdr else theme["text"]
            tc_xml.append(
                "<a:tc>"
                f'<a:txBody><a:bodyPr wrap="square" lIns="64008" rIns="64008" tIns="45720" bIns="45720"/>'
                "<a:lstStyle/>"
                f'<a:p><a:pPr algn="l"/><a:r><a:rPr lang="en-US" sz="{cell_font * 100}"'
                f'{bold_attr} dirty="0">'
                f'<a:solidFill><a:srgbClr val="{text_hex}"/></a:solidFill>'
                '</a:rPr>'
                f'<a:t>{xml_escape(val)}</a:t></a:r></a:p></a:txBody>'
                f'<a:tcPr marL="64008" marR="64008" anchor="ctr">'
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


def _slide_bg(color_hex: str) -> str:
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
) -> tuple[list[dict], bool]:
    pt = init_pt
    while pt >= min_pt:
        total_h = 0.0
        for ln in lines:
            _, h_in = measure_text_lines(ln, pt, box_w)
            total_h += h_in + 0.09
        if total_h <= box_h:
            paras = [
                {
                    "text": ln,
                    "size": pt,
                    "color": color,
                    "bullet": bullet,
                    "bullet_color": bullet_color,
                }
                for ln in lines
            ]
            return paras, False
        pt -= 1.0
    paras = [
        {
            "text": ln,
            "size": min_pt,
            "color": color,
            "bullet": bullet,
            "bullet_color": bullet_color,
        }
        for ln in lines
    ]
    return paras, True


def _build_slide_xml(
    slide: dict,
    idx: int,
    total: int,
    deck_title: str,
    theme: dict,
) -> tuple[str, list[str]]:
    layout = str(slide.get("layout", "bullets")).strip().lower()
    shapes: list[str] = []
    warnings: list[str] = []
    sid = 2

    # Top accent bar + footer
    shapes.append(_sp_shape(sid, "TopAccent", 0.0, 0.0, SLIDE_W_IN, 0.08, theme["accent"]))
    sid += 1
    shapes.append(
        _text_box(
            sid,
            "FooterLeft",
            0.55,
            6.98,
            8.5,
            0.32,
            [{"text": deck_title[:90], "size": 10, "color": theme["muted"]}],
            pad_x=0.02,
            pad_y=0.01,
        )
    )
    sid += 1
    shapes.append(
        _text_box(
            sid,
            "FooterRight",
            SLIDE_W_IN - 1.45,
            6.98,
            0.9,
            0.32,
            [{"text": f"{idx + 1} / {total}", "size": 10, "color": theme["muted"], "align": "r"}],
            pad_x=0.02,
            pad_y=0.01,
        )
    )
    sid += 1

    title = str(slide.get("title", "")).strip()
    subtitle = str(slide.get("subtitle", "")).strip()

    if layout == "title":
        sh = slide.get("section_label") or "PRESENTATION"
        shapes.append(_text_box(sid, "Kicker", 0.75, 1.45, 10.8, 0.45, [{"text": sh, "size": 13, "bold": True, "color": theme["accent"]}]))
        sid += 1
        t_paras, clamp = _fit_paragraphs([title or "Slide Title"], 11.6, 2.2, 40.0, 24.0, theme["text"])
        if clamp:
            warnings.append(f"slide {idx + 1}: title clamped at minimum size")
        shapes.append(_text_box(sid, "MainTitle", 0.75, 2.0, 11.8, 2.3, t_paras))
        sid += 1
        shapes.append(_sp_shape(sid, "TitleRule", 0.75, 4.45, 2.2, 0.06, theme["accent"]))
        sid += 1
        if subtitle:
            s_paras, clamp_s = _fit_paragraphs([subtitle], 11.4, 1.4, 20.0, 14.0, theme["muted"])
            if clamp_s:
                warnings.append(f"slide {idx + 1}: subtitle clamped at minimum size")
            shapes.append(_text_box(sid, "Subtitle", 0.75, 4.72, 11.5, 1.5, s_paras))
            sid += 1
        elif slide.get("notes"):
            shapes.append(
                _text_box(
                    sid,
                    "Notes",
                    0.75,
                    4.72,
                    11.5,
                    1.2,
                    [{"text": str(slide.get("notes")), "size": 15, "color": theme["muted"]}],
                )
            )
            sid += 1

    elif layout == "section":
        kicker = str(slide.get("section_label", "SECTION"))
        shapes.append(_text_box(sid, "SectionKicker", 0.85, 2.1, 10.8, 0.45, [{"text": kicker, "size": 14, "bold": True, "color": theme["accent2"]}]))
        sid += 1
        t_paras, _ = _fit_paragraphs([title or "Section"], 11.4, 2.0, 36.0, 24.0, theme["text"])
        shapes.append(_text_box(sid, "SectionTitle", 0.85, 2.6, 11.5, 2.1, t_paras))
        sid += 1
        if subtitle:
            shapes.append(_text_box(sid, "SectionSub", 0.85, 4.75, 11.2, 1.2, [{"text": subtitle, "size": 17, "color": theme["muted"]}]))
            sid += 1

    elif layout == "two_col":
        t_paras, _ = _fit_paragraphs([title or "Overview"], 11.8, 0.95, 28.0, 20.0, theme["text"])
        shapes.append(_text_box(sid, "Heading", 0.65, 0.45, 12.0, 0.98, t_paras))
        sid += 1
        cols = slide.get("columns")
        if not isinstance(cols, list) or len(cols) < 2:
            if isinstance(slide.get("columns"), list):
                cols = cols or []
            else:
                cols = [
                    {"heading": "Points", "bullets": slide.get("bullets", [])},
                    {"heading": "Key Details", "bullets": slide.get("bullets", [])},
                ]
        for ci, col in enumerate(cols[:2]):
            cx = 0.65 + ci * 6.15
            cw = 5.9
            ch = 5.4
            shapes.append(_sp_shape(sid, f"Card{ci}", cx, 1.55, cw, ch, theme["card"], theme["border"]))
            sid += 1
            heading = str(col.get("heading", f"Column {ci + 1}"))
            shapes.append(_text_box(sid, f"ColHead{ci}", cx + 0.15, 1.7, cw - 0.3, 0.5, [{"text": heading, "size": 17, "bold": True, "color": theme["accent"]}]))
            sid += 1
            items = [str(b) for b in col.get("bullets", col.get("items", [])) if str(b).strip()]
            if items:
                paras, clamped = _fit_paragraphs(items, cw - 0.35, 4.25, 15.5, 11.0, theme["text"], bullet=True, bullet_color=theme["accent"])
                if clamped:
                    warnings.append(f"slide {idx + 1} col {ci + 1}: text clamped")
                shapes.append(_text_box(sid, f"ColBody{ci}", cx + 0.15, 2.28, cw - 0.3, 4.45, paras))
                sid += 1

    elif layout == "stats":
        t_paras, _ = _fit_paragraphs([title or "Key Metrics"], 11.8, 0.95, 28.0, 20.0, theme["text"])
        shapes.append(_text_box(sid, "Heading", 0.65, 0.45, 12.0, 0.98, t_paras))
        sid += 1
        metrics = slide.get("metrics") or slide.get("stats") or []
        if isinstance(metrics, dict):
            metrics = [{"value": str(v), "label": str(k)} for k, v in metrics.items()]
        metrics = metrics[:4]
        n = max(1, len(metrics))
        gap = 0.32
        cw = (12.03 - gap * (n - 1)) / n
        for mi, m in enumerate(metrics):
            mx = 0.65 + mi * (cw + gap)
            shapes.append(_sp_shape(sid, f"StatCard{mi}", mx, 1.75, cw, 3.85, theme["card"], theme["border"]))
            sid += 1
            val = str(m.get("value", ""))
            lbl = str(m.get("label", ""))
            unit = str(m.get("unit", ""))
            v_paras, _ = _fit_paragraphs([val], cw - 0.35, 1.25, 36.0, 22.0, theme["accent"])
            shapes.append(_text_box(sid, f"StatVal{mi}", mx + 0.15, 2.05, cw - 0.3, 1.35, v_paras, valign="ctr"))
            sid += 1
            if unit:
                shapes.append(_text_box(sid, f"StatUnit{mi}", mx + 0.15, 3.4, cw - 0.3, 0.45, [{"text": unit, "size": 13, "color": theme["accent2"]}]))
                sid += 1
            l_paras, _ = _fit_paragraphs([lbl], cw - 0.35, 1.25, 15.0, 11.0, theme["text"])
            shapes.append(_text_box(sid, f"StatLbl{mi}", mx + 0.15, 3.92, cw - 0.3, 1.45, l_paras))
            sid += 1
        takeaway = str(slide.get("takeaway", "")).strip()
        if takeaway:
            shapes.append(_text_box(sid, "Takeaway", 0.65, 5.85, 12.0, 0.8, [{"text": takeaway, "size": 15, "color": theme["muted"]}]))
            sid += 1

    elif layout == "table":
        t_paras, _ = _fit_paragraphs([title or "Data Table"], 11.8, 0.88, 27.0, 20.0, theme["text"])
        shapes.append(_text_box(sid, "Heading", 0.65, 0.42, 12.0, 0.92, t_paras))
        sid += 1
        headers = [str(h) for h in slide.get("headers", [])]
        rows = [[str(c) for c in r] for r in slide.get("rows", [])]
        shapes.append(_table_frame(sid, "DataTable", 0.65, 1.55, 12.0, 5.05, headers, rows, theme))
        sid += 1

    elif layout == "code":
        t_paras, _ = _fit_paragraphs([title or "Code Example"], 11.8, 0.88, 27.0, 20.0, theme["text"])
        shapes.append(_text_box(sid, "Heading", 0.65, 0.42, 12.0, 0.92, t_paras))
        sid += 1
        shapes.append(_sp_shape(sid, "CodePanel", 0.65, 1.5, 12.02, 5.2, theme["code_bg"], theme["border"]))
        sid += 1
        code = str(slide.get("code", "")).strip()
        lines = code.splitlines()[:24] or [""]
        code_paras, clamped = _fit_paragraphs(lines, 11.5, 4.85, 13.0, 9.5, "E2E8F0")
        if clamped:
            warnings.append(f"slide {idx + 1}: code truncated supply")
        shapes.append(_text_box(sid, "CodeBox", 0.82, 1.65, 11.68, 4.9, code_paras))
        sid += 1

    else:  # bullets / default
        t_paras, _ = _fit_paragraphs([title or "Slide"], 11.8, 1.05, 28.0, 20.0, theme["text"])
        shapes.append(_text_box(sid, "Heading", 0.65, 0.45, 12.0, 1.08, t_paras))
        sid += 1
        shapes.append(_sp_shape(sid, "TitleRule", 0.65, 1.36, 1.5, 0.05, theme["accent"]))
        sid += 1
        bullets = [str(b) for b in slide.get("bullets", []) if str(b).strip()]
        if bullets:
            paras, clamped = _fit_paragraphs(bullets, 11.7, 4.95, 18.5, 12.5, theme["text"], bullet=True, bullet_color=theme["accent"])
            if clamped:
                warnings.append(f"slide {idx + 1}: bullets clamped at min font size")
            shapes.append(_text_box(sid, "Bullets", 0.72, 1.62, 11.9, 5.15, paras))
            sid += 1

    xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
        'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
        f'<p:cSld>{_slide_bg(theme["bg"])}<p:spTree>'
        '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
        '<p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/>'
        '<a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>'
        f"{''.join(shapes)}"
        "</p:spTree></p:cSld>"
        '<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>'
        "</p:sld>"
    )
    return xml, warnings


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
        "<p:cSld><p:bg><p:bgRef idx=\"1001\"><a:schemeClr val=\"bg1\"/></p:bgRef></p:bg>"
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

    for i, s in enumerate(slides):
        if not isinstance(s, dict):
            return {"ok": False, "error": f"slide {i + 1} must be a JSON object"}
        xml, warns = _build_slide_xml(s, i, total, deck_title, theme)
        slide_xmls.append(xml)
        all_warnings.extend(warns)

    os.makedirs(os.path.dirname(os.path.abspath(out_path)) or ".", exist_ok=True)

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
    slide_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" '
        'Target="../slideLayouts/slideLayout1.xml"/>'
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
        for i, xml in enumerate(slide_xmls):
            zf.writestr(f"ppt/slides/slide{i + 1}.xml", xml)
            zf.writestr(f"ppt/slides/_rels/slide{i + 1}.xml.rels", slide_rels)

    return {
        "ok": True,
        "path": out_path,
        "slides": total,
        "theme": theme_name,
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
                # Allow footer closer to bottom edge; check left/right/top safety margin
                if b["x"] < margin_emu // 2:
                    errors.append(f"slide {idx + 1} '{b['name']}': left margin < 0.11in")
                if b["x"] + b["w"] > SLIDE_W_EMU - margin_emu // 2:
                    errors.append(f"slide {idx + 1} '{b['name']}': right margin clipped")
                if b["y"] < 0:
                    errors.append(f"slide {idx + 1} '{b['name']}': negative Y coordinate")
                if b["y"] + b["h"] > SLIDE_H_EMU + 5000:
                    errors.append(f"slide {idx + 1} '{b['name']}': bottom clipped")
            # Pairwise overlap among text-bearing shapes / tables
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
                    # Corner background dominant color
                    bg = px[0]
                    non_bg = sum(
                        1
                        for r, g, b in px
                        if abs(r - bg[0]) + abs(g - bg[1]) + abs(b - bg[2]) > 36
                    )
                    ratio = non_bg / max(1, len(px))
                    slide_metrics.append({"slide": idx + 1, "non_bg_ratio": round(ratio, 4), "size": [w, h]})
                    if ratio < 0.014:
                        errors.append(f"slide {idx + 1}: rendered nearly blank (non_bg_ratio={ratio:.3f})")
                    elif ratio > 0.82:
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
