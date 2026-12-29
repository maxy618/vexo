#!/usr/bin/env python3
"""Vexo Document Studio: PDF builder (Typst / HTML->LibreOffice / WeasyPrint) and verifier."""

from __future__ import annotations

import html
import json
import math
import os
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
    },
    "modern": {
        "left": "22mm",
        "right": "22mm",
        "top": "20mm",
        "bottom": "20mm",
        "font": "'Liberation Sans', Arial, sans-serif",
        "size": "10.5pt",
        "line-height": "1.35",
        "indent": "0mm",
        "align": "left",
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


def _html_from_spec(spec: dict) -> str:
    preset = str(spec.get("preset", "modern")).lower()
    cfg = dict(PRESET_CSS.get(preset, PRESET_CSS["modern"]))
    margins = spec.get("margins_mm")
    if isinstance(margins, dict):
        for side in ("left", "right", "top", "bottom"):
            if side in margins:
                cfg[side] = _to_mm(float(margins[side]))

    esc = html.escape
    parts = []
    if spec.get("title"):
        parts.append(f'<h1 class="doc-title">{esc(str(spec["title"]))}</h1>')
    if spec.get("subtitle"):
        parts.append(f'<p class="doc-subtitle">{esc(str(spec["subtitle"]))}</p>')
    for b in spec.get("blocks", []):
        if not isinstance(b, dict):
            continue
        t = str(b.get("type", "paragraph")).lower()
        if t == "heading":
            lvl = min(3, max(2, int(b.get("level", 1)) + 1))
            parts.append(f"<h{lvl}>{esc(str(b.get('text', '')))}</h{lvl}>")
        elif t == "paragraph":
            parts.append(f"<p>{esc(str(b.get('text', '')))}</p>")
        elif t == "bullets":
            items = "".join(f"<li>{esc(str(x))}</li>" for x in b.get("items", []))
            parts.append(f"<ul>{items}</ul>")
        elif t == "table":
            headers = b.get("headers", [])
            rows = b.get("rows", [])
            thead = (
                "<thead><tr>"
                + "".join(f"<th>{esc(str(h))}</th>" for h in headers)
                + "</tr></thead>"
                if headers
                else ""
            )
            tbody = "".join(
                "<tr>" + "".join(f"<td>{esc(str(c))}</td>" for c in r) + "</tr>"
                for r in rows
            )
            parts.append(f'<table class="data">{thead}<tbody>{tbody}</tbody></table>')
        elif t == "code":
            parts.append(f"<pre><code>{esc(str(b.get('text', '')))}</code></pre>")
        elif t == "callout":
            title = f"<strong>{esc(str(b['title']))}</strong> " if b.get("title") else ""
            parts.append(f'<div class="callout">{title}{esc(str(b.get("text", "")))}</div>')
        elif t == "page_break":
            parts.append('<div class="page-break"></div>')
        else:
            parts.append(f"<p>{esc(str(b.get('text', '')))}</p>")

    css = f"""
    @page {{
      size: A4;
      margin: {cfg['top']} {cfg['right']} {cfg['bottom']} {cfg['left']};
    }}
    body {{
      font-family: {cfg['font']};
      font-size: {cfg['size']};
      line-height: {cfg['line-height']};
      color: #111827;
      margin: 0;
      padding: 0;
    }}
    .doc-title {{
      font-size: 1.55em;
      text-align: center;
      margin: 0 0 4mm 0;
      break-after: avoid;
    }}
    .doc-subtitle {{
      text-align: center;
      color: #475569;
      margin: 0 0 6mm 0;
      break-after: avoid;
    }}
    h2, h3, h4 {{
      color: #0f172a;
      margin-top: 5mm;
      margin-bottom: 2mm;
      break-after: avoid;
    }}
    p {{
      text-indent: {cfg['indent']};
      text-align: {cfg['align']};
      margin: 0 0 3mm 0;
    }}
    ul {{
      margin: 0 0 3mm 0;
      padding-left: 6mm;
    }}
    table.data {{
      width: 100%;
      border-collapse: collapse;
      margin: 3mm 0 4mm 0;
      font-size: 0.92em;
      break-inside: avoid;
    }}
    table.data th, table.data td {{
      border: 0.6pt solid #cbd5e1;
      padding: 1.5mm 2mm;
      text-align: left;
    }}
    table.data th {{
      background: #e8eef5;
      font-weight: bold;
    }}
    pre {{
      background: #f1f5f9;
      padding: 3mm;
      font-family: 'Liberation Mono', 'DejaVu Sans Mono', monospace;
      font-size: 0.86em;
      white-space: pre-wrap;
      break-inside: avoid;
      border-radius: 2mm;
    }}
    .callout {{
      border-left: 1.2mm solid #1d4ed8;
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
        "<title>" + esc(str(spec.get("title", "Document"))) + "</title>"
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
