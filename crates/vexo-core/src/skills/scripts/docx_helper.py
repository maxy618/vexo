#!/usr/bin/env python3
"""Vexo Document Studio: pure-stdlib OOXML DOCX builder and deterministic verifier.

Supports exact millimeter margins (including GOST 30/15/20/20mm), 1.5 line spacing,
1.25cm first-line indent, keep_with_next headings, cantSplit + repeating-header tables,
and LibreOffice PDF/PNG layout verification without requiring python-docx.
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

MM_TO_TWIP = 56.692913

PRESETS = {
    "gost": {
        "page_mm": {"w": 210, "h": 297},
        "margins_mm": {"left": 30, "right": 15, "top": 20, "bottom": 20},
        "font": "Liberation Serif",
        "mono_font": "Liberation Mono",
        "body_pt": 14,
        "table_pt": 11,
        "line_spacing": 1.5,
        "first_line_indent_mm": 12.5,
        "align": "both",
    },
    "modern": {
        "page_mm": {"w": 210, "h": 297},
        "margins_mm": {"left": 22, "right": 22, "top": 20, "bottom": 20},
        "font": "Liberation Sans",
        "mono_font": "Liberation Mono",
        "body_pt": 11,
        "table_pt": 10,
        "line_spacing": 1.25,
        "first_line_indent_mm": 0.0,
        "align": "left",
    },
}


def _mm_to_twip(mm: float) -> int:
    return int(round(mm * MM_TO_TWIP))


def _rpr(font: str, size_pt: float, bold: bool = False, color: str | None = None) -> str:
    half_pts = int(round(size_pt * 2))
    b = "<w:b/>" if bold else ""
    col = f'<w:color w:val="{color}"/>' if color else ""
    return (
        f'<w:rPr><w:rFonts w:ascii="{xml_escape(font)}" w:hAnsi="{xml_escape(font)}" w:cs="{xml_escape(font)}"/>'
        f"{b}{col}<w:sz w:val=\"{half_pts}\"/><w:szCs w:val=\"{half_pts}\"/></w:rPr>"
    )


def _run(text: str, font: str, size_pt: float, bold: bool = False, color: str | None = None) -> str:
    return f"<w:r>{_rpr(font, size_pt, bold, color)}<w:t xml:space=\"preserve\">{xml_escape(text)}</w:t></w:r>"


def _spacing(line_mult: float, after_pt: float = 4.0) -> str:
    line_240 = int(round(240 * line_mult))
    after_twip = int(round(after_pt * 20))
    return f'<w:spacing w:line="{line_240}" w:lineRule="auto" w:after="{after_twip}"/>'


def _build_table(headers: list[str], rows: list[list[str]], cfg: dict) -> str:
    ncols = max([len(headers)] + [len(r) for r in rows] + [1])
    text_w_mm = cfg["page_mm"]["w"] - cfg["margins_mm"]["left"] - cfg["margins_mm"]["right"]
    col_w_twip = max(700, _mm_to_twip(text_w_mm) // ncols)
    border = "D1D5DB"

    grid = "".join(f'<w:gridCol w:w="{col_w_twip}"/>' for _ in range(ncols))
    tbl_pr = (
        "<w:tblPr>"
        f'<w:tblW w:w="{_mm_to_twip(text_w_mm)}" w:type="dxa"/>'
        "<w:tblLayout w:type=\"fixed\"/>"
        "<w:tblBorders>"
        f'<w:top w:val="single" w:sz="6" w:color="{border}"/>'
        f'<w:left w:val="single" w:sz="6" w:color="{border}"/>'
        f'<w:bottom w:val="single" w:sz="6" w:color="{border}"/>'
        f'<w:right w:val="single" w:sz="6" w:color="{border}"/>'
        f'<w:insideH w:val="single" w:sz="4" w:color="{border}"/>'
        f'<w:insideV w:val="single" w:sz="4" w:color="{border}"/>'
        "</w:tblBorders>"
        '<w:tblCellMar><w:top w:w="70" w:type="dxa"/><w:left w:w="110" w:type="dxa"/>'
        '<w:bottom w:w="70" w:type="dxa"/><w:right w:w="110" w:type="dxa"/></w:tblCellMar>'
        "</w:tblPr>"
    )

    def make_row(cells: list[str], is_header: bool) -> str:
        row_pr = "<w:trPr><w:cantSplit/>" + ("<w:tblHeader/>" if is_header else "") + "</w:trPr>"
        tcs = []
        for ci in range(ncols):
            val = str(cells[ci]) if ci < len(cells) else ""
            shade = '<w:shd w:val="clear" w:color="auto" w:fill="E8EEF5"/>' if is_header else ""
            tc_pr = f"<w:tcPr><w:tcW w:w=\"{col_w_twip}\" w:type=\"dxa\"/>{shade}</w:tcPr>"
            para = (
                "<w:p><w:pPr>"
                + _spacing(1.15, 2.0)
                + '<w:jc w:val="left"/>'
                + "</w:pPr>"
                + _run(val, cfg["font"], cfg["table_pt"], bold=is_header)
                + "</w:p>"
            )
            tcs.append(f"<w:tc>{tc_pr}{para}</w:tc>")
        return f"<w:tr>{row_pr}{''.join(tcs)}</w:tr>"

    trs = []
    if headers:
        trs.append(make_row(headers, True))
    for r in rows:
        trs.append(make_row(r, False))
    return f"<w:tbl>{tbl_pr}<w:tblGrid>{grid}</w:tblGrid>{''.join(trs)}</w:tbl>"


def _make_docx_xml(spec: dict) -> tuple[str, dict]:
    preset_name = str(spec.get("preset", "modern")).lower()
    base = PRESETS.get(preset_name, PRESETS["modern"])
    cfg = {
        "page_mm": dict(base["page_mm"]),
        "margins_mm": dict(base["margins_mm"]),
        "font": spec.get("font") or base["font"],
        "mono_font": base["mono_font"],
        "body_pt": float(spec.get("body_pt", base["body_pt"])),
        "table_pt": float(base["table_pt"]),
        "line_spacing": float(spec.get("line_spacing", base["line_spacing"])),
        "first_line_indent_mm": float(
            spec.get("first_line_indent_mm", base["first_line_indent_mm"])
        ),
        "align": str(spec.get("align", base["align"])),
    }
    custom_margins = spec.get("margins_mm")
    if isinstance(custom_margins, dict):
        for side in ("left", "right", "top", "bottom"):
            if side in custom_margins:
                cfg["margins_mm"][side] = float(custom_margins[side])

    blocks: list[dict] = []
    ref = spec.get("reference") or spec.get("title")
    if ref:
        blocks.append({"type": "title", "text": str(ref)})
    if spec.get("subtitle"):
        blocks.append({"type": "subtitle", "text": str(spec["subtitle"])})
    for b in spec.get("blocks", []):
        if isinstance(b, dict):
            blocks.append(b)

    body_parts: list[str] = []
    body_font = cfg["font"]
    mono_font = cfg["mono_font"]
    body_pt = cfg["body_pt"]
    line_sp = cfg["line_spacing"]
    indent_twip = _mm_to_twip(cfg["first_line_indent_mm"])
    body_align = cfg["align"]

    for b in blocks:
        btype = str(b.get("type", "paragraph")).strip().lower()
        if btype == "title":
            txt = str(b.get("text", "")).strip()
            body_parts.append(
                "<w:p><w:pPr><w:jc w:val=\"center\"/><w:keepNext/><w:keepLines/>"
                + _spacing(1.15, 10.0)
                + "</w:pPr>"
                + _run(txt, body_font, body_pt + 4.0, bold=True)
                + "</w:p>"
            )
        elif btype == "subtitle":
            txt = str(b.get("text", "")).strip()
            body_parts.append(
                "<w:p><w:pPr><w:jc w:val=\"center\"/><w:keepNext/><w:keepLines/>"
                + _spacing(1.15, 10.0)
                + "</w:pPr>"
                + _run(txt, body_font, body_pt + 1.0, color="475569")
                + "</w:p>"
            )
        elif btype == "heading":
            level = int(b.get("level", 1))
            txt = str(b.get("text", "")).strip()
            size = max(body_pt, body_pt + (2.5 if level == 1 else 1.0))
            body_parts.append(
                "<w:p><w:pPr><w:keepNext/><w:keepLines/>"
                + _spacing(1.15, 6.0)
                + f'<w:outlineLvl w:val="{max(0, level - 1)}"/>'
                + '<w:jc w:val="left"/></w:pPr>'
                + _run(txt, body_font, size, bold=True, color="0F172A")
                + "</w:p>"
            )
        elif btype == "paragraph":
            txt = str(b.get("text", "")).strip()
            indent_xml = f'<w:ind w:firstLine="{indent_twip}"/>' if indent_twip > 0 else ""
            body_parts.append(
                "<w:p><w:pPr>"
                + _spacing(line_sp, 6.0)
                + indent_xml
                + f'<w:jc w:val="{body_align}"/>'
                + "</w:pPr>"
                + _run(txt, body_font, body_pt)
                + "</w:p>"
            )
        elif btype == "bullets":
            for item in b.get("items", []):
                txt = str(item).strip()
                body_parts.append(
                    "<w:p><w:pPr>"
                    + _spacing(line_sp, 3.0)
                    + '<w:ind w:left="420" w:hanging="240"/><w:jc w:val="left"/></w:pPr>'
                    + _run(f"• {txt}", body_font, body_pt)
                    + "</w:p>"
                )
        elif btype == "table":
            headers = [str(h) for h in b.get("headers", [])]
            rows = [[str(c) for c in r] for r in b.get("rows", [])]
            body_parts.append(_build_table(headers, rows, cfg))
            body_parts.append("<w:p><w:pPr>" + _spacing(1.0, 4.0) + "</w:pPr></w:p>")
        elif btype == "code":
            txt = str(b.get("text", "")).strip()
            lines = txt.splitlines() or [""]
            runs = []
            for idx, ln in enumerate(lines):
                runs.append(_run(ln, mono_font, max(9.0, body_pt - 2.0), color="1E293B"))
                if idx < len(lines) - 1:
                    runs.append("<w:r><w:br/></w:r>")
            body_parts.append(
                "<w:p><w:pPr><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F1F5F9\"/>"
                + _spacing(1.15, 6.0)
                + '<w:jc w:val="left"/></w:pPr>'
                + "".join(runs)
                + "</w:p>"
            )
        elif btype == "callout":
            title = str(b.get("title", "")).strip()
            txt = str(b.get("text", "")).strip()
            combined = f"{title}: {txt}" if title else txt
            body_parts.append(
                "<w:p><w:pPr><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"EFF6FF\"/>"
                "<w:pBdr><w:left w:val=\"single\" w:sz=\"24\" w:space=\"8\" w:color=\"1D4ED8\"/></w:pBdr>"
                + _spacing(1.25, 6.0)
                + '<w:jc w:val="left"/></w:pPr>'
                + _run(combined, body_font, body_pt, bold=False, color="1E3A8A")
                + "</w:p>"
            )
        elif btype == "page_break":
            body_parts.append('<w:p><w:r><w:br w:type="page"/></w:r></w:p>')
        else:
            txt = str(b.get("text", "")).strip()
            if txt:
                body_parts.append(
                    "<w:p><w:pPr>"
                    + _spacing(line_sp, 6.0)
                    + f'<w:jc w:val="{body_align}"/>'
                    + "</w:pPr>"
                    + _run(txt, body_font, body_pt)
                    + "</w:p>"
                )

    m = cfg["margins_mm"]
    pg_mar = (
        f'<w:pgMar w:top="{_mm_to_twip(m["top"])}" '
        f'w:right="{_mm_to_twip(m["right"])}" '
        f'w:bottom="{_mm_to_twip(m["bottom"])}" '
        f'w:left="{_mm_to_twip(m["left"])}" w:header="567" w:footer="567" w:gutter="0"/>'
    )
    sect_pr = (
        "<w:sectPr>"
        '<w:footerReference w:type="default" r:id="rIdFooter1"/>'
        f'<w:pgSz w:w="{_mm_to_twip(cfg["page_mm"]["w"])}" w:h="{_mm_to_twip(cfg["page_mm"]["h"])}"/>'
        f"{pg_mar}"
        "</w:sectPr>"
    )
    doc_xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">'
        f"<w:body>{''.join(body_parts)}{sect_pr}</w:body></w:document>"
    )
    return doc_xml, cfg


def _footer_xml(font: str) -> str:
    return (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<w:ftr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
        '<w:p><w:pPr><w:jc w:val="center"/></w:pPr>'
        + _run("Page ", font, 9.0, color="64748B")
        + '<w:r><w:fldChar w:fldCharType="begin"/></w:r>'
        + '<w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>'
        + '<w:r><w:fldChar w:fldCharType="end"/></w:r>'
        + "</w:p></w:ftr>"
    )


def _styles_xml(font: str, body_pt: float) -> str:
    return (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
        "<w:docDefaults><w:rPrDefault><w:rPr>"
        f'<w:rFonts w:ascii="{xml_escape(font)}" w:hAnsi="{xml_escape(font)}" w:cs="{xml_escape(font)}"/>'
        f'<w:sz w:val="{int(round(body_pt * 2))}"/><w:szCs w:val="{int(round(body_pt * 2))}"/>'
        '</w:rPr></w:rPrDefault></w:docDefaults>'
        '<w:style w:type="paragraph" w:default="1" w:styleId="Normal">'
        '<w:name w:val="Normal"/></w:style>'
        "</w:styles>"
    )


def build_docx(spec: dict, out_path: str) -> dict:
    doc_xml, cfg = _make_docx_xml(spec)
    os.makedirs(os.path.dirname(os.path.abspath(out_path)) or ".", exist_ok=True)

    content_types = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        '<Override PartName="/word/styles.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
        '<Override PartName="/word/footer1.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"/>'
        "</Types>"
    )
    root_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" '
        'Target="word/document.xml"/>'
        "</Relationships>"
    )
    doc_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rIdStyles" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" '
        'Target="styles.xml"/>'
        '<Relationship Id="rIdFooter1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer" '
        'Target="footer1.xml"/>'
        "</Relationships>"
    )

    with zipfile.ZipFile(out_path, "w", zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("[Content_Types].xml", content_types)
        zf.writestr("_rels/.rels", root_rels)
        zf.writestr("word/document.xml", doc_xml)
        zf.writestr("word/styles.xml", _styles_xml(cfg["font"], cfg["body_pt"]))
        zf.writestr("word/footer1.xml", _footer_xml(cfg["font"]))
        zf.writestr("word/_rels/document.xml.rels", doc_rels)

    return {
        "ok": True,
        "path": out_path,
        "margins_mm": cfg["margins_mm"],
        "font": cfg["font"],
        "body_pt": cfg["body_pt"],
        "line_spacing": cfg["line_spacing"],
        "first_line_indent_mm": cfg["first_line_indent_mm"],
    }


def _office_to_pdf_pngs(docx_path: str, out_dir: str, dpi: int = 120) -> tuple[str | None, list[str], str | None]:
    soffice = shutil.which("soffice") or shutil.which("libreoffice")
    if not soffice:
        return None, [], "soffice not installed; skipped PDF/PNG checks"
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
                docx_path,
            ],
            capture_output=True,
            text=True,
            timeout=60,
        )
        if proc.returncode != 0:
            return None, [], f"soffice failed: {(proc.stderr or proc.stdout).strip()[:160]}"
    except subprocess.TimeoutExpired:
        return None, [], "soffice timed out after 60s"
    finally:
        shutil.rmtree(profile, ignore_errors=True)

    stem = os.path.splitext(os.path.basename(docx_path))[0]
    pdf_path = os.path.join(out_dir, f"{stem}.pdf")
    if not os.path.exists(pdf_path):
        return None, [], "soffice produced no PDF"
    pdftoppm = shutil.which("pdftoppm")
    if not pdftoppm:
        return pdf_path, [], None
    prefix = os.path.join(out_dir, "docpage")
    subprocess.run([pdftoppm, "-png", "-r", str(dpi), pdf_path, prefix], capture_output=True, timeout=45)
    pages = sorted(
        os.path.join(out_dir, f)
        for f in os.listdir(out_dir)
        if f.startswith("docpage") and f.endswith(".png")
    )
    return pdf_path, pages, None


def _make_contact_sheet(page_paths: list[str], out_path: str) -> str | None:
    try:
        from PIL import Image, ImageDraw
    except Exception:
        return None
    if not page_paths:
        return None
    thumbs = []
    for p in page_paths[:8]:
        try:
            im = Image.open(p).convert("RGB")
            im.thumbnail((420, 594))
            thumbs.append(im)
        except Exception:
            continue
    if not thumbs:
        return None
    cols = min(4, len(thumbs))
    rows = math.ceil(len(thumbs) / cols)
    cw, ch, pad = 420, 594, 16
    sheet = Image.new("RGB", (cols * cw + (cols + 1) * pad, rows * ch + (rows + 1) * pad), (226, 232, 240))
    draw = ImageDraw.Draw(sheet)
    for idx, im in enumerate(thumbs):
        r, c = divmod(idx, cols)
        x = pad + c * (cw + pad)
        y = pad + r * (ch + pad)
        sheet.paste(im, (x, y))
        draw.rectangle([x, y, x + cw, y + ch], outline=(51, 65, 85), width=2)
        draw.text((x + 8, y + 6), f"Page {idx + 1}", fill=(15, 23, 42))
    sheet.save(out_path)
    return out_path


def verify_docx(
    docx_path: str,
    expected_margins_mm: dict | None = None,
    min_pages: int | None = None,
    max_pages: int | None = None,
    render_dir: str | None = None,
) -> dict:
    errors: list[str] = []
    warnings: list[str] = []
    margins_mm: dict[str, float] = {}
    pages: list[str] = []
    pdf_path = None
    contact_sheet = None

    if not os.path.exists(docx_path):
        return {"ok": False, "errors": [f"file not found: {docx_path}"], "warnings": [], "pages": 0}

    try:
        zf = zipfile.ZipFile(docx_path, "r")
    except Exception as exc:
        return {"ok": False, "errors": [f"invalid docx archive: {exc}"], "warnings": [], "pages": 0}

    with zf:
        if "word/document.xml" not in zf.namelist():
            errors.append("missing word/document.xml")
        else:
            xml_text = zf.read("word/document.xml").decode("utf-8", errors="replace")
            try:
                root = ET.fromstring(xml_text)
            except Exception as exc:
                errors.append(f"invalid document.xml: {exc}")
                root = None
            if root is not None:
                ns_w = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
                pg_mar = root.find(f".//{ns_w}pgMar")
                if pg_mar is None:
                    errors.append("missing w:pgMar margins definition")
                else:
                    for side in ("top", "right", "bottom", "left"):
                        val = pg_mar.attrib.get(f"{ns_w}{side}")
                        if val is not None:
                            margins_mm[side] = round(int(val) / MM_TO_TWIP, 2)
                if expected_margins_mm:
                    for side, expected in expected_margins_mm.items():
                        actual = margins_mm.get(side)
                        if actual is None or abs(actual - float(expected)) > 1.0:
                            errors.append(
                                f"margin '{side}' mismatch: got {actual}mm, expected {expected}mm"
                            )
                all_text = " ".join(t.text or "" for t in root.iter(f"{ns_w}t"))
                for bad in ("**", "```", "Lorem ipsum", "TODO"):
                    if bad in all_text:
                        errors.append(f"leaked raw formatting/placeholder text: '{bad}'")
                if re.search(r"(^|\s)##\s+", all_text):
                    errors.append("leaked raw markdown heading '## '")
                if root.find(f".//{ns_w}keepNext") is None and root.find(f".//{ns_w}outlineLvl") is not None:
                    warnings.append("headings found without w:keepNext")

    if render_dir:
        os.makedirs(render_dir, exist_ok=True)
        pdf_path, pages, err = _office_to_pdf_pngs(docx_path, render_dir)
        if err:
            warnings.append(err)
        if pages:
            n_pages = len(pages)
            if min_pages is not None and n_pages < min_pages:
                errors.append(f"page count {n_pages} < min_pages {min_pages}")
            if max_pages is not None and n_pages > max_pages:
                errors.append(f"page count {n_pages} > max_pages {max_pages}")
            try:
                from PIL import Image

                for idx, p in enumerate(pages):
                    im = Image.open(p).convert("RGB")
                    gray = im.convert("L")
                    w, h = gray.size
                    hist = gray.histogram()
                    non_white = sum(hist[:245])
                    ratio = non_white / max(1, w * h)
                    if ratio < 0.004:
                        errors.append(f"page {idx + 1}: rendered almost blank (ink_ratio={ratio:.4f})")
                contact_sheet = _make_contact_sheet(pages, os.path.join(render_dir, "doc_contact_sheet.png"))
            except Exception as exc:
                warnings.append(f"pixel telemetry skipped: {exc}")

    return {
        "ok": len(errors) == 0,
        "pages": len(pages),
        "margins_mm": margins_mm,
        "pdf": pdf_path,
        "errors": errors,
        "warnings": warnings,
        "contact_sheet": contact_sheet,
    }


def _cli() -> None:
    if len(sys.argv) < 3:
        print(json.dumps({"ok": False, "error": "usage: build <spec.json> <out.docx> | verify <doc.docx> [render_dir]"}))
        sys.exit(2)
    cmd = sys.argv[1]
    if cmd == "build":
        with open(sys.argv[2], "r", encoding="utf-8") as f:
            spec = json.load(f)
        res = build_docx(spec, sys.argv[3])
    elif cmd == "verify":
        res = verify_docx(sys.argv[2], render_dir=sys.argv[3] if len(sys.argv) > 3 else None)
    else:
        res = {"ok": False, "error": f"unknown command: {cmd}"}
    print(json.dumps(res, ensure_ascii=False))
    sys.exit(0 if res.get("ok") else 1)


if __name__ == "__main__":
    _cli()
