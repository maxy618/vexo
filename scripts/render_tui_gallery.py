#!/usr/bin/env python3
"""Render the TUI gallery JSON snapshots to PNGs and labeled contact sheets."""

import importlib.util
import json
import os
import sys
from pathlib import Path
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
SCRATCH = Path(os.environ.get("VEXO_GALLERY_DIR", "/tmp/opencode/tui-gallery"))
SNAPSHOTS = SCRATCH / "snapshots.json"
OUT = SCRATCH / "renders"
OUT.mkdir(parents=True, exist_ok=True)

spec = importlib.util.spec_from_file_location("render_assets", ROOT / "scripts" / "render_assets.py")
ra = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ra)


def render_one(name: str, snap: dict, fonts):
    reg, bold = fonts
    w = snap["w"]
    h = snap["h"]
    cell_w = max(7, int(round(reg.getlength("M"))))
    cell_h = max(14, int(round(15 * 1.18)))
    pad_x = 20
    top_y = 46
    win_w = pad_x * 2 + w * cell_w + 28
    win_h = top_y + (h + 1) * cell_h + 28
    title = f"vexo tui · {name}"[:52]
    img = ra.draw_window(win_w, win_h, title, fonts)
    draw = ImageDraw.Draw(img)
    y_off = max(1, (cell_h - int(reg.size * 1.10)) // 2)
    draw.text((pad_x, top_y + y_off), "maxim@linux:~$ vexo", font=reg, fill=ra.SUCCESS)
    ra.paint_buffer(draw, snap, pad_x, top_y + cell_h, fonts, cell_w, cell_h)
    path = OUT / f"{name}.png"
    img.save(path)
    return img


def make_sheet(name: str, items: list[tuple[str, Image.Image]], cols: int = 2):
    if not items:
        return
    thumb_w = max(im.width for _, im in items)
    label_h = 26
    gap = 14
    rows = (len(items) + cols - 1) // cols
    row_heights = []
    for r in range(rows):
        row_items = items[r * cols : (r + 1) * cols]
        row_heights.append(max(im.height for _, im in row_items) + label_h)
    width = cols * thumb_w + (cols + 1) * gap
    height = sum(row_heights) + (rows + 1) * gap
    sheet = Image.new("RGB", (width, height), (7, 9, 13))
    draw = ImageDraw.Draw(sheet)
    fonts = ra.load_fonts(14)
    reg, _ = fonts
    y = gap
    for r in range(rows):
        row_items = items[r * cols : (r + 1) * cols]
        x = gap
        for label, im in row_items:
            draw.text((x + 8, y + 2), label, font=reg, fill=ra.TEXT)
            sheet.paste(im, (x, y + label_h))
            x += thumb_w + gap
        y += row_heights[r] + gap
    path = SCRATCH / f"sheet-{name}.png"
    sheet.save(path)
    print(f"sheet {name}: {path} ({len(items)} renders, {width}x{height})")


def main():
    data = json.loads(SNAPSHOTS.read_text())
    fonts = ra.load_fonts(15)
    images = {}
    for name, snap in data.items():
        images[name] = render_one(name, snap, fonts)
        print(f"render {name}: {snap['w']}x{snap['h']} -> {OUT / (name + '.png')}")
    make_sheet(
        "composer",
        [
            (n, images[n])
            for n in ["idle_input", "at_popup", "narrow_idle", "followup", "followup_inspector"]
            if n in images
        ],
        2,
    )
    make_sheet(
        "working",
        [
            (n, images[n])
            for n in [
                "thinking",
                "working_steps",
                "working_composer_popup",
                "inspector",
                "narrow_working",
                "confirm",
                "confirm_guide",
                "confirm_full",
                "confirm_blocked",
                "narrow_confirm",
            ]
            if n in images
        ],
        2,
    )
    make_sheet(
        "surfaces",
        [
            (n, images[n])
            for n in [
                "settings",
                "settings_edit",
                "settings_provider",
                "update",
                "update_installing",
                "update_result",
                "api_key",
                "api_key_error",
                "summary_done",
                "summary_session",
                "summary_error",
            ]
            if n in images
        ],
        2,
    )
    make_sheet(
        "themes",
        [
            (name, images[f"theme_{name}"])
            for name in ["aurora", "nord", "tokyo-night", "catppuccin", "gruvbox", "monochrome"]
            if f"theme_{name}" in images
        ],
        2,
    )
    make_sheet(
        "mascots",
        [
            (label, images[key])
            for label, key in [
                ("Full · 100x24", "idle_input"),
                ("Compact · 76x16", "mascot_compact"),
                ("Mini · 56x12", "mascot_mini"),
                ("Hidden · 40x10", "mascot_hidden"),
            ]
            if key in images
        ],
        2,
    )


if __name__ == "__main__":
    sys.exit(main())
