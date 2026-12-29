#!/usr/bin/env python3
"""Vexo Document Studio: PDF builder (WeasyPrint / LibreOffice) and verifier.

Supports rich presets (`modern`, `report`, `executive`, `gost`), running headers and
automatic `page / pages` footers, inline **bold** / *italic* / `code` typography,
KPI cards, two-column blocks, inline crisp vector SVG charts, timelines, numbered steps,
pull-quotes, dividers, and embedded local images.
"""

from __future__ import annotations

import html
import json
import math
import os
import re
import shutil
import subprocess
import sys
import tempfile

PRESET_CSS = {
    "gost": {
        "left": "30mm",
        "right": "15mm",
        "top": "20mm",
        "bottom": "20mm",
        "font": "'Liberation Serif', Georgia, serif",
        "size": "13pt",
        "line-height": "1.5",
        "indent": "12.5mm",
        "align": "justify",
        "accent": "#1d4ed8",
        "heading": "'Liberation Sans', Arial, sans-serif",
    },
    "modern": {
        "left": "22mm",
        "right": "22mm",
        "top": "20mm",
        "bottom": "20mm",
        "font": "'Liberation Sans', Arial, sans-serif",
        "size": "10.5pt",
        "line-height": "1.38",
        "indent": "0mm",
        "align": "left",
        "accent": "#0284c7",
        "heading": "'Liberation Sans', Arial, sans-serif",
    },
    "report": {
        "left": "20mm",
        "right": "20mm",
        "top": "18mm",
        "bottom": "18mm",
        "font": "'Liberation Sans', Arial, sans-serif",
        "size": "11pt",
        "line-height": "1.45",
        "indent": "0mm",
        "align": "left",
        "accent": "#2563eb",
        "heading": "'Liberation Sans', Arial, sans-serif",
    },
    "executive": {
        "left": "22mm",
        "right": "22mm",
        "top": "22mm",
        "bottom": "20mm",
        "font": "'Liberation Sans', Arial, sans-serif",
        "size": "10.5pt",
        "line-height": "1.42",
        "indent": "0mm",
        "align": "left",
        "accent": "#0f766e",
        "heading": "'Liberation Sans', Arial, sans-serif",
    },
}


def _to_mm(val: float, unit: str = "mm") -> str:
    if unit == "mm":
        return f"{val}mm"
    if unit == "in":
        return f"{val * 25.4:.2f}mm"
    if unit == "cm":
        return f"{val * 10:.2f}mm"
    if unit == "pt":
        return f"{val * 25.4 / 72.0:.2f}mm"
    return f"{val}mm"


def _inline_md(text: str) -> str:
    """Escape HTML and convert inline `code`, **bold**, *italic* safely."""
    raw = str(text or "")
    placeholder = "\x00CODE{}\x00"
    codes: list[str] = []

    def repl_code(m):
        codes.append(html.escape(m.group(1)))
        return placeholder.format(len(codes) - 1)

    s = re.sub(r"`([^`]+)`", repl_code, raw)
    s = html.escape(s)
    s = re.sub(r"\*\*([^*]+)\*\*", r"<strong>\1</strong>", s)
    s = re.sub(r"(?<!\*)\*([^*\s][^*]*)\*(?!\*)", r"<em>\1</em>", s)
    for i, c in enumerate(codes):
        s = s.replace(f"\x00CODE{i}\x00", f"<code>{c}</code>")
    return s


def _svg_chart(items: list[dict], accent: str, accent2: str) -> str:
    bars = []
    max_v = 1.0
    for it in items[:8]:
        if isinstance(it, dict):
            v = float(it.get("value", 0.0))
            lbl = str(it.get("label", ""))
        elif isinstance(it, (list, tuple)) and len(it) >= 2:
            lbl, v = str(it[0]), float(it[1])
        else:
            continue
        max_v = max(max_v, v)
        bars.append((lbl, v))
    if not bars:
        return ""
    row_h = 28
    h = len(bars) * row_h + 16
    w = 620
    lbl_w = 180
    track_w = w - lbl_w - 80
    rows = []
    palette = [accent, accent2, "#f59e0b", "#10b981"]
    for idx, (lbl, v) in enumerate(bars):
        y = 10 + idx * row_h
        bw = max(8.0, (v / max_v) * track_w)
        col = palette[idx % len(palette)]
        disp = html.escape(lbl[:24])
        rows.append(
            f'<text x="0" y="{y + 16}" font-size="11.5" fill="#1e293b">{disp}</text>'
            f'<rect x="{lbl_w}" y="{y + 3}" width="{track_w}" height="16" rx="8" fill="#e2e8f0"/>'
            f'<rect x="{lbl_w}" y="{y + 3}" width="{bw:.1f}" height="16" rx="8" fill="{col}"/>'
            f'<text x="{lbl_w + track_w + 10}" y="{y + 16}" font-size="11.5" font-weight="700" fill="#0f172a">{v:g}</text>'
        )
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="100%" height="{h}">{"".join(rows)}</svg>'


def _html_from_spec(spec: dict) -> str:
    preset = str(spec.get("preset", "modern")).lower()
    cfg = dict(PRESET_CSS.get(preset, PRESET_CSS["modern"]))
    margins = spec.get("margins_mm")
    if isinstance(margins, dict):
        for side in ("left", "right", "top", "bottom"):
            if side in margins:
                cfg[side] = _to_mm(float(margins[side]))

    doc_title = str(spec.get("title", "Document"))
    parts = []
    has_cover = False
    blocks = list(spec.get("blocks", []))
    if isinstance(spec.get("cover"), dict):
        blocks.insert(0, {"type": "cover", **spec["cover"]})
    elif blocks and isinstance(blocks[0], dict) and str(blocks[0].get("type", "")).lower() == "cover":
        has_cover = True

    if not has_cover and spec.get("title"):
        parts.append(f'<h1 class="doc-title">{_inline_md(spec["title"])}</h1>')
        if spec.get("subtitle"):
            parts.append(f'<p class="doc-subtitle">{_inline_md(spec["subtitle"])}</p>')

    for b in blocks:
        if not isinstance(b, dict):
            continue
        t = str(b.get("type", "paragraph")).lower()
        if t == "cover":
            has_cover = True
            kt = b.get("kicker") or b.get("label") or ""
            ctitle = b.get("title") or doc_title
            csub = b.get("subtitle") or spec.get("subtitle") or ""
            meta = b.get("meta") or []
            if isinstance(meta, str):
                meta = [meta]
            meta_html = "".join(f'<div class="cover-meta">{_inline_md(m)}</div>' for m in meta)
            parts.append(
                '<section class="cover">'
                + (f'<div class="cover-kicker">{_inline_md(kt)}</div>' if kt else "")
                + f'<h1 class="cover-title">{_inline_md(ctitle)}</h1>'
                + (f'<p class="cover-sub">{_inline_md(csub)}</p>' if csub else "")
                + meta_html
                + "</section>"
            )
        elif t == "heading":
            lvl = min(3, max(2, int(b.get("level", 1)) + 1))
            parts.append(f"<h{lvl}>{_inline_md(b.get('text', ''))}</h{lvl}>")
        elif t == "paragraph":
            parts.append(f"<p>{_inline_md(b.get('text', ''))}</p>")
        elif t == "bullets":
            items = "".join(f"<li>{_inline_md(x)}</li>" for x in b.get("items", []))
            parts.append(f"<ul>{items}</ul>")
        elif t == "numbered":
            items = "".join(f"<li>{_inline_md(x)}</li>" for x in b.get("items", []))
            parts.append(f"<ol>{items}</ol>")
        elif t == "kpi_row":
            items = b.get("items") or b.get("metrics") or []
            cards = []
            for m in items[:4]:
                val = str(m.get("value", "")) if isinstance(m, dict) else ""
                lbl = str(m.get("label", "")) if isinstance(m, dict) else str(m)
                cards.append(
                    f'<div class="kpi-card"><div class="kpi-val">{_inline_md(val)}</div>'
                    f'<div class="kpi-lbl">{_inline_md(lbl)}</div></div>'
                )
            if cards:
                parts.append(f'<div class="kpi-grid">{"".join(cards)}</div>')
        elif t == "two_col":
            lh = str(b.get("left_title", "Overview"))
            rh = str(b.get("right_title", "Key Points"))
            li = "".join(f"<li>{_inline_md(x)}</li>" for x in b.get("left", []))
            ri = "".join(f"<li>{_inline_md(x)}</li>" for x in b.get("right", []))
            parts.append(
                '<div class="two-col">'
                f'<div class="col-card"><h3>{_inline_md(lh)}</h3><ul>{li}</ul></div>'
                f'<div class="col-card"><h3>{_inline_md(rh)}</h3><ul>{ri}</ul></div>'
                "</div>"
            )
        elif t == "chart":
            items = b.get("items") or b.get("bars") or b.get("data") or []
            svg = _svg_chart(items, cfg["accent"], "#0284c7")
            if svg:
                parts.append(f'<div class="chart-box">{svg}</div>')
        elif t == "timeline":
            steps = b.get("steps") or b.get("items") or []
            rows = []
            for idx, st in enumerate(steps[:6]):
                if isinstance(st, dict):
                    head = str(st.get("title") or st.get("heading") or f"Step {idx + 1}")
                    body = str(st.get("text") or st.get("body") or "")
                    phase = str(st.get("phase") or st.get("date") or f"0{idx + 1}")
                else:
                    head, body, phase = str(st), "", f"0{idx + 1}"
                rows.append(
                    f'<div class="tl-item"><div class="tl-badge">{_inline_md(phase)}</div>'
                    f'<div><div class="tl-head">{_inline_md(head)}</div>'
                    f'<div class="tl-body">{_inline_md(body)}</div></div></div>'
                )
            if rows:
                parts.append(f'<div class="timeline">{"".join(rows)}</div>')
        elif t == "quote":
            txt = _inline_md(b.get("text", ""))
            author = _inline_md(b.get("author", ""))
            parts.append(
                f'<blockquote class="quote"><p>“{txt}”</p>'
                + (f"<cite>- {author}</cite>" if author else "")
                + "</blockquote>"
            )
        elif t == "divider":
            parts.append('<hr class="divider"/>')
        elif t == "image":
            img_path = str(b.get("path") or b.get("src") or "")
            if img_path and os.path.exists(img_path):
                uri = "file://" + os.path.abspath(img_path)
                cap = str(b.get("caption", "")).strip()
                parts.append(
                    f'<figure class="img-fig"><img src="{html.escape(uri)}" alt="figure"/>'
                    + (f"<figcaption>{_inline_md(cap)}</figcaption>" if cap else "")
                    + "</figure>"
                )
        elif t == "table":
            headers = b.get("headers", [])
            rows = b.get("rows", [])
            thead = (
                "<thead><tr>"
                + "".join(f"<th>{_inline_md(h)}</th>" for h in headers)
                + "</tr></thead>"
                if headers
                else ""
            )
            tbody = "".join(
                "<tr>" + "".join(f"<td>{_inline_md(c)}</td>" for c in r) + "</tr>"
                for r in rows
            )
            parts.append(f'<table class="data">{thead}<tbody>{tbody}</tbody></table>')
        elif t == "code":
            parts.append(f"<pre><code>{html.escape(str(b.get('text', '')))}</code></pre>")
        elif t == "callout":
            title = f"<strong>{_inline_md(str(b['title']))}</strong> " if b.get("title") else ""
            parts.append(f'<div class="callout">{title}{_inline_md(str(b.get("text", "")))}</div>')
        elif t == "page_break":
            parts.append('<div class="page-break"></div>')
        else:
            parts.append(f"<p>{_inline_md(str(b.get('text', '')))}</p>")

    first_page_rule = (
        "@page :first { @top-left { content: none; } @bottom-center { content: none; } }"
        if has_cover
        else ""
    )
    run_title = doc_title.replace('"', "'")[:60]
    accent = cfg["accent"]
    css = f"""
    @page {{
      size: A4;
      margin: {cfg['top']} {cfg['right']} {cfg['bottom']} {cfg['left']};
      @top-left {{
        content: "{run_title}";
        font-family: {cfg['font']};
        font-size: 8.5pt;
        color: #64748b;
      }}
      @top-right {{
        content: "Vexo Document Studio";
        font-family: {cfg['font']};
        font-size: 8.5pt;
        color: {accent};
      }}
      @bottom-center {{
        content: counter(page) " / " counter(pages);
        font-family: {cfg['font']};
        font-size: 8.5pt;
        color: #64748b;
      }}
    }}
    {first_page_rule}
    body {{
      font-family: {cfg['font']};
      font-size: {cfg['size']};
      line-height: {cfg['line-height']};
      color: #111827;
      margin: 0;
      padding: 0;
    }}
    code {{
      font-family: 'Liberation Mono', 'DejaVu Sans Mono', monospace;
      font-size: 0.88em;
      background: #f1f5f9;
      padding: 0.1em 0.3em;
      border-radius: 3px;
    }}
    .doc-title, .cover-title {{
      font-family: {cfg['heading']};
      font-size: 1.7em;
      line-height: 1.15;
      text-align: center;
      margin: 0 0 4mm 0;
      color: #0f172a;
      break-after: avoid;
    }}
    .doc-subtitle, .cover-sub {{
      text-align: center;
      font-size: 1.1em;
      color: #475569;
      margin: 0 0 6mm 0;
      break-after: avoid;
    }}
    .cover {{
      padding: 18mm 0 12mm 0;
      border-bottom: 1.5mm solid {accent};
      margin-bottom: 8mm;
      break-after: page;
    }}
    .cover-kicker {{
      font-size: 0.85em;
      font-weight: 700;
      letter-spacing: 0.08em;
      text-transform: uppercase;
      color: {accent};
      margin-bottom: 3mm;
    }}
    .cover-title {{
      text-align: left;
      font-size: 2.2em;
      margin-bottom: 4mm;
    }}
    .cover-sub {{
      text-align: left;
      font-size: 1.15em;
      margin-bottom: 6mm;
    }}
    .cover-meta {{
      font-size: 0.92em;
      color: #64748b;
      margin-bottom: 1.5mm;
    }}
    h2, h3, h4 {{
      font-family: {cfg['heading']};
      color: #0f172a;
      margin-top: 6mm;
      margin-bottom: 2mm;
      break-after: avoid;
    }}
    p {{
      text-indent: {cfg['indent']};
      text-align: {cfg['align']};
      margin: 0 0 3mm 0;
    }}
    ul, ol {{
      margin: 0 0 3mm 0;
      padding-left: 6mm;
    }}
    li {{
      margin-bottom: 1.2mm;
    }}
    .kpi-grid {{
      display: flex;
      gap: 3mm;
      margin: 4mm 0 5mm 0;
      break-inside: avoid;
    }}
    .kpi-card {{
      flex: 1;
      background: #f8fafc;
      border-top: 1mm solid {accent};
      border-radius: 2mm;
      padding: 3mm 2.5mm;
      text-align: center;
    }}
    .kpi-val {{
      font-size: 1.45em;
      font-weight: 700;
      color: {accent};
    }}
    .kpi-lbl {{
      font-size: 0.82em;
      color: #475569;
      margin-top: 1mm;
    }}
    .two-col {{
      display: flex;
      gap: 4mm;
      margin: 3mm 0 4mm 0;
      break-inside: avoid;
    }}
    .col-card {{
      flex: 1;
      background: #f8fafc;
      border: 0.4mm solid #cbd5e1;
      border-radius: 2mm;
      padding: 3mm 3.5mm;
    }}
    .col-card h3 {{
      margin-top: 0;
      font-size: 1.05em;
      color: {accent};
    }}
    .chart-box {{
      background: #f8fafc;
      border: 0.4mm solid #cbd5e1;
      border-radius: 2mm;
      padding: 3mm;
      margin: 3mm 0 5mm 0;
      break-inside: avoid;
    }}
    .timeline {{
      margin: 3mm 0 5mm 0;
    }}
    .tl-item {{
      display: flex;
      gap: 3mm;
      margin-bottom: 3mm;
      break-inside: avoid;
    }}
    .tl-badge {{
      min-width: 12mm;
      height: 12mm;
      border-radius: 6mm;
      background: {accent};
      color: #ffffff;
      font-weight: 700;
      font-size: 0.85em;
      display: flex;
      align-items: center;
      justify-content: center;
      text-align: center;
      padding-top: 2.2mm;
      box-sizing: border-box;
    }}
    .tl-head {{
      font-weight: 700;
      color: #0f172a;
    }}
    .tl-body {{
      color: #475569;
      font-size: 0.94em;
    }}
    .quote {{
      border-left: 1.4mm solid {accent};
      background: #f8fafc;
      padding: 3.5mm 4.5mm;
      margin: 4mm 0;
      border-radius: 0 2mm 2mm 0;
      break-inside: avoid;
    }}
    .quote p {{
      font-style: italic;
      font-size: 1.08em;
      color: #0f172a;
      margin: 0 0 1.5mm 0;
      text-indent: 0;
    }}
    .quote cite {{
      font-style: normal;
      font-weight: 700;
      font-size: 0.9em;
      color: {accent};
    }}
    .divider {{
      border: none;
      border-top: 0.5mm solid #cbd5e1;
      margin: 5mm 0;
    }}
    .img-fig {{
      margin: 4mm 0;
      text-align: center;
      break-inside: avoid;
    }}
    .img-fig img {{
      max-width: 100%;
      max-height: 110mm;
      border-radius: 2mm;
    }}
    .img-fig figcaption {{
      font-size: 0.86em;
      color: #64748b;
      margin-top: 1.5mm;
    }}
    table.data {{
      width: 100%;
      border-collapse: collapse;
      margin: 3mm 0 4mm 0;
      font-size: 0.92em;
      break-inside: avoid;
    }}
    table.data th, table.data td {{
      border: 0.35mm solid #cbd5e1;
      padding: 1.8mm 2.2mm;
      text-align: left;
    }}
    table.data th {{
      background: {accent};
      color: #ffffff;
      font-weight: bold;
    }}
    table.data tr:nth-child(even) td {{
      background: #f8fafc;
    }}
    pre {{
      background: #f1f5f9;
      border-left: 1mm solid {accent};
      padding: 3mm;
      font-family: 'Liberation Mono', 'DejaVu Sans Mono', monospace;
      font-size: 0.86em;
      white-space: pre-wrap;
      break-inside: avoid;
      border-radius: 1.5mm;
    }}
    .callout {{
      border-left: 1.2mm solid {accent};
      background: #eff6ff;
      padding: 2.5mm 3mm;
      margin: 3mm 0;
      break-inside: avoid;
    }}
    .page-break {{
      break-after: page;
    }}
    """
    return (
        '<?xml version="1.0" encoding="UTF-8"?>'
        "<!DOCTYPE html>"
        '<html lang="en"><head><meta charset="utf-8"/>'
        "<title>" + html.escape(doc_title) + "</title>"
        f"<style>{css}</style></head><body>{''.join(parts)}</body></html>"
    )


def _build_with_soffice(html_path: str, out_pdf: str) -> tuple[bool, str]:
    soffice = shutil.which("soffice") or shutil.which("libreoffice")
    if not soffice:
        return False, "soffice not installed"
    profile = tempfile.mkdtemp(prefix="vexo-lo-prof-")
    out_dir = tempfile.mkdtemp(prefix="vexo-pdf-out-")
    try:
        proc = subprocess.run(
            [
                soffice,
                "--headless",
                "--norestore",
                f"-env:UserInstallation=file://{profile}",
                "--convert-to",
                "pdf:writer_web_pdf_Export",
                "--outdir",
                out_dir,
                html_path,
            ],
            capture_output=True,
            text=True,
            timeout=60,
        )
        stem = os.path.splitext(os.path.basename(html_path))[0]
        produced = os.path.join(out_dir, f"{stem}.pdf")
        if proc.returncode != 0 or not os.path.exists(produced):
            return False, f"soffice html->pdf failed: {(proc.stderr or proc.stdout).strip()[:140]}"
        shutil.copyfile(produced, out_pdf)
        return True, ""
    except subprocess.TimeoutExpired:
        return False, "soffice timed out"
    finally:
        shutil.rmtree(profile, ignore_errors=True)
        shutil.rmtree(out_dir, ignore_errors=True)


def build_pdf(spec: dict, out_path: str) -> dict:
    os.makedirs(os.path.dirname(os.path.abspath(out_path)) or ".", exist_ok=True)
    html_doc = _html_from_spec(spec)
    tmp_html = tempfile.NamedTemporaryFile(
        mode="w", suffix=".html", prefix="vexo-pdf-", delete=False, encoding="utf-8"
    )
    try:
        tmp_html.write(html_doc)
        tmp_html.close()

        weasy = shutil.which("weasyprint")
        if weasy:
            proc = subprocess.run(
                [weasy, tmp_html.name, out_path],
                capture_output=True,
                text=True,
                timeout=60,
            )
            if proc.returncode == 0 and os.path.exists(out_path):
                return {"ok": True, "path": out_path, "engine": "weasyprint"}

        ok, err = _build_with_soffice(tmp_html.name, out_path)
        if ok:
            return {"ok": True, "path": out_path, "engine": "libreoffice"}
        return {"ok": False, "error": err}
    finally:
        try:
            os.unlink(tmp_html.name)
        except OSError:
            pass


def verify_pdf(
    pdf_path: str,
    required_text: list[str] | None = None,
    min_pages: int | None = None,
    max_pages: int | None = None,
    render_dir: str | None = None,
) -> dict:
    errors: list[str] = []
    warnings: list[str] = []
    pages: list[str] = []
    contact_sheet = None

    if not os.path.exists(pdf_path):
        return {"ok": False, "errors": [f"file not found: {pdf_path}"], "warnings": [], "pages": 0}
    size = os.path.getsize(pdf_path)
    if size < 500:
        errors.append(f"PDF too small ({size} bytes)")
    with open(pdf_path, "rb") as f:
        header = f.read(5)
    if header != b"%PDF-":
        errors.append("file does not start with %PDF- header")

    if required_text:
        pdftotext = shutil.which("pdftotext")
        if pdftotext:
            proc = subprocess.run([pdftotext, pdf_path, "-"], capture_output=True, text=True, timeout=30)
            text = proc.stdout or ""
            compact = " ".join(text.split()).lower()
            for req in required_text:
                if " ".join(str(req).split()).lower() not in compact:
                    errors.append(f"required text missing from PDF: '{req}'")
        else:
            warnings.append("pdftotext not installed; skipped text extraction check")

    if render_dir:
        os.makedirs(render_dir, exist_ok=True)
        pdftoppm = shutil.which("pdftoppm")
        if pdftoppm:
            prefix = os.path.join(render_dir, "pdfpage")
            subprocess.run([pdftoppm, "-png", "-r", "120", pdf_path, prefix], capture_output=True, timeout=45)
            pages = sorted(
                os.path.join(render_dir, f)
                for f in os.listdir(render_dir)
                if f.startswith("pdfpage") and f.endswith(".png")
            )
            n_pages = len(pages)
            if min_pages is not None and n_pages < min_pages:
                errors.append(f"PDF page count {n_pages} < min_pages {min_pages}")
            if max_pages is not None and n_pages > max_pages:
                errors.append(f"PDF page count {n_pages} > max_pages {max_pages}")
            try:
                from PIL import Image, ImageDraw

                thumbs = []
                for idx, p in enumerate(pages):
                    im = Image.open(p).convert("RGB")
                    gray = im.convert("L")
                    w, h = gray.size
                    non_white = sum(gray.histogram()[:245])
                    ratio = non_white / max(1, w * h)
                    if ratio < 0.004:
                        errors.append(f"PDF page {idx + 1}: rendered almost blank (ink_ratio={ratio:.4f})")
                    if len(thumbs) < 8:
                        im.thumbnail((420, 594))
                        thumbs.append(im)
                if thumbs:
                    cols = min(4, len(thumbs))
                    rows = math.ceil(len(thumbs) / cols)
                    cw, ch, pad = 420, 594, 16
                    sheet = Image.new(
                        "RGB",
                        (cols * cw + (cols + 1) * pad, rows * ch + (rows + 1) * pad),
                        (226, 232, 240),
                    )
                    draw = ImageDraw.Draw(sheet)
                    for idx, im in enumerate(thumbs):
                        r, c = divmod(idx, cols)
                        x = pad + c * (cw + pad)
                        y = pad + r * (ch + pad)
                        sheet.paste(im, (x, y))
                        draw.rectangle([x, y, x + cw, y + ch], outline=(51, 65, 85), width=2)
                        draw.text((x + 8, y + 6), f"Page {idx + 1}", fill=(15, 23, 42))
                    cs_path = os.path.join(render_dir, "pdf_contact_sheet.png")
                    sheet.save(cs_path)
                    contact_sheet = cs_path
            except Exception as exc:
                warnings.append(f"pixel telemetry skipped: {exc}")
        else:
            warnings.append("pdftoppm not installed; skipped PNG render checks")

    return {
        "ok": len(errors) == 0,
        "pages": len(pages),
        "bytes": size,
        "errors": errors,
        "warnings": warnings,
        "contact_sheet": contact_sheet,
    }


def _cli() -> None:
    if len(sys.argv) < 3:
        print(json.dumps({"ok": False, "error": "usage: build <spec.json> <out.pdf> | verify <file.pdf> [render_dir]"}))
        sys.exit(2)
    cmd = sys.argv[1]
    if cmd == "build":
        with open(sys.argv[2], "r", encoding="utf-8") as f:
            spec = json.load(f)
        res = build_pdf(spec, sys.argv[3])
    elif cmd == "verify":
        res = verify_pdf(sys.argv[2], render_dir=sys.argv[3] if len(sys.argv) > 3 else None)
    else:
        res = {"ok": False, "error": f"unknown command: {cmd}"}
    print(json.dumps(res, ensure_ascii=False))
    sys.exit(0 if res.get("ok") else 1)


if __name__ == "__main__":
    _cli()
