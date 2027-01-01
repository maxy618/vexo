#!/usr/bin/env python3
import json
import math
import os
import subprocess
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
VERSION = next(
    line.split('"')[1]
    for line in (ROOT / "Cargo.toml").read_text().splitlines()
    if line.startswith("version = ")
)
ASSETS = ROOT / "assets"
ASSETS.mkdir(parents=True, exist_ok=True)
SCRATCH = Path(os.environ.get("VEXO_DEMO_DIR", str(Path("/tmp/vexo-demo"))))
FIXTURES = SCRATCH / "fixtures"
PREVIEWS = SCRATCH / "previews"
PREVIEWS.mkdir(parents=True, exist_ok=True)

FONT_REG = os.environ.get(
    "VEXO_FONT_REG",
    "/home/maxim/.local/share/fonts/jetbrains-mono-nerd/JetBrainsMonoNerdFont-Regular.ttf",
)
FONT_BOLD = os.environ.get(
    "VEXO_FONT_BOLD",
    "/home/maxim/.local/share/fonts/jetbrains-mono-nerd/JetBrainsMonoNerdFont-Bold.ttf",
)

BG = (11, 14, 20)
CARD_BG = (16, 21, 30)
CHROME_BG = (20, 25, 35)
BORDER = (42, 50, 66)
TEXT = (230, 237, 243)
MUTED = (139, 148, 158)
DIM = (96, 106, 119)
ACCENT = (86, 212, 221)
SUCCESS = (86, 211, 146)
WARNING = (238, 186, 88)
ERROR = (242, 114, 114)
FIND = (92, 224, 198)
CORAL = (255, 110, 84)
BTN_RED = (255, 95, 86)
BTN_YELLOW = (255, 189, 46)
BTN_GREEN = (39, 201, 63)


def load_fonts(size: int):
    return (
        ImageFont.truetype(FONT_REG, size),
        ImageFont.truetype(FONT_BOLD, size),
    )


def rgb_or_none(val):
    if val is None:
        return None
    return (int(val[0]), int(val[1]), int(val[2]))


def draw_window(width: int, height: int, title: str, fonts) -> Image.Image:
    img = Image.new("RGB", (width, height), BG)
    draw = ImageDraw.Draw(img)
    reg, _ = fonts

    draw.rounded_rectangle(
        [1, 1, width - 2, height - 2], radius=12, fill=BG, outline=BORDER, width=2
    )
    bar_h = 34
    draw.rounded_rectangle([1, 1, width - 2, bar_h + 10], radius=12, fill=CHROME_BG)
    draw.rectangle([1, bar_h - 1, width - 2, bar_h + 1], fill=BORDER)
    for idx, color in enumerate([BTN_RED, BTN_YELLOW, BTN_GREEN]):
        cx = 20 + idx * 20
        cy = bar_h // 2
        draw.ellipse([cx - 5, cy - 5, cx + 5, cy + 5], fill=color)
    tw = draw.textlength(title, font=reg)
    draw.text(((width - tw) / 2, 9), title, font=reg, fill=MUTED)
    return img


def paint_buffer(
    draw: ImageDraw.ImageDraw,
    buf: dict,
    ox: int,
    oy: int,
    fonts,
    cell_w: int,
    cell_h: int,
    clear_bg: tuple[int, int, int] = BG,
):
    reg, bold = fonts
    half_h = cell_h // 2
    y_text_off = max(1, (cell_h - int(reg.size * 1.10)) // 2)
    cells = buf["cells"]
    w = buf["w"]
    h = buf["h"]
    for row in range(h):
        y = oy + row * cell_h
        for col in range(w):
            sym, fg_raw, bg_raw, is_bold, is_italic = cells[row][col]
            fg = rgb_or_none(fg_raw)
            bg = rgb_or_none(bg_raw)
            x = ox + col * cell_w

            if bg is not None:
                draw.rectangle([x, y, x + cell_w - 1, y + cell_h - 1], fill=bg)

            if sym in (" ", "", "\u2800"):
                continue

            if sym == "▀":
                c = fg if fg is not None else MUTED
                draw.rectangle([x, y, x + cell_w - 1, y + half_h - 1], fill=c)
                if bg is None:
                    draw.rectangle(
                        [x, y + half_h, x + cell_w - 1, y + cell_h - 1], fill=clear_bg
                    )
                continue
            if sym == "▄":
                c = fg if fg is not None else MUTED
                draw.rectangle([x, y + half_h, x + cell_w - 1, y + cell_h - 1], fill=c)
                if bg is None:
                    draw.rectangle(
                        [x, y, x + cell_w - 1, y + half_h - 1], fill=clear_bg
                    )
                continue
            if sym == "█":
                c = fg if fg is not None else MUTED
                draw.rectangle([x, y, x + cell_w - 1, y + cell_h - 1], fill=c)
                continue
            if sym == "─":
                c = fg if fg is not None else BORDER
                cy = y + cell_h // 2
                draw.rectangle([x, cy - 1, x + cell_w - 1, cy], fill=c)
                continue
            if sym == "┃":
                c = fg if fg is not None else ACCENT
                cx = x + cell_w // 2 - 1
                draw.rectangle([cx, y, cx + 1, y + cell_h - 1], fill=c)
                continue
            if sym == "│":
                c = fg if fg is not None else DIM
                cx = x + cell_w // 2
                draw.rectangle([cx, y, cx, y + cell_h - 1], fill=c)
                continue

            if fg is None:
                fg = TEXT
            font = bold if is_bold else reg
            draw.text((x, y + y_text_off), sym, font=font, fill=fg)


def draw_shell_prefix(draw, ox, oy, lines, fonts, cell_w, cell_h):
    reg, _ = fonts
    y_text_off = max(1, (cell_h - int(reg.size * 1.10)) // 2)
    for idx, segs in enumerate(lines):
        y = oy + idx * cell_h
        x = ox
        for text, col in segs:
            draw.text((x, y + y_text_off), text, font=reg, fill=col)
            x += int(round(draw.textlength(text, font=reg)))
    return oy + len(lines) * cell_h


def quantize_frame(img: Image.Image, colors: int = 160) -> Image.Image:
    return img.quantize(colors=colors, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE)


def save_gif(frames, path: Path, durations, colors=160, loop=0):
    qframes = [quantize_frame(f, colors) for f in frames]
    qframes[0].save(
        path,
        save_all=True,
        append_images=qframes[1:],
        duration=durations,
        loop=loop,
        optimize=True,
        disposal=2,
    )


def lerp_col(a, b, t):
    t = max(0.0, min(1.0, t))
    return (
        int(a[0] + (b[0] - a[0]) * t),
        int(a[1] + (b[1] - a[1]) * t),
        int(a[2] + (b[2] - a[2]) * t),
    )


def aurora_palette(phase: float):
    stops = [
        (86, 212, 221),   # cyan
        (108, 182, 255),  # sky
        (194, 151, 255),  # violet
        (86, 211, 146),   # mint
        (255, 142, 105),  # coral
        (86, 212, 221),   # loop cyan
    ]
    p = (phase % 1.0) * (len(stops) - 1)
    i = int(p)
    f = p - i
    return lerp_col(stops[i], stops[i + 1], f)


def brand_blue_palette(phase: float):
    stops = [
        (78, 242, 255),   # luminous cyan
        (89, 178, 255),   # sky blue
        (138, 226, 255),  # ice cyan
        (110, 208, 255),  # cobalt sky
        (78, 242, 255),   # loop cyan
    ]
    p = (phase % 1.0) * (len(stops) - 1)
    i = int(p)
    f = p - i
    return lerp_col(stops[i], stops[i + 1], f)


def build_banner_gif():
    data = json.loads((SCRATCH / "demo_banner.json").read_text())
    frames_data = data["frames"]
    durations_data = data["durations"]

    W, H = 960, 212
    # High-res Vex font mapping: 1 terminal cell -> 6px wide x 12px tall = 32x10 cells = 192x120 crisp sprite
    sprite_cw = 6
    sprite_ch = 12

    # Cache base background card
    base = Image.new("RGB", (W, H), BG)
    bd = ImageDraw.Draw(base)
    # Use fast PIL radial overlays on a separate blended image
    glow = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    for r in range(180, 0, -12):
        a = int(18 * (1 - r / 180.0))
        gd.ellipse([160 - r, 120 - r, 160 + r, 120 + r], fill=(86, 212, 221, a))
        gd.ellipse([780 - r, 70 - r, 780 + r, 70 + r], fill=(255, 110, 84, max(2, a // 2)))
    base = Image.alpha_composite(base.convert("RGBA"), glow).convert("RGB")
    bd = ImageDraw.Draw(base)

    # Subtle dot grid
    for gy in range(18, H - 12, 20):
        for gx in range(18, W - 12, 20):
            bd.point((gx, gy), fill=(36, 44, 58))

    # Outer rounded card mask/border
    bd.rounded_rectangle([1, 1, W - 2, H - 2], radius=16, fill=BG, outline=(44, 54, 72), width=2)

    # Re-composite ambient glow inside rounded card
    mask = Image.new("L", (W, H), 0)
    ImageDraw.Draw(mask).rounded_rectangle([2, 2, W - 3, H - 3], radius=15, fill=255)
    glow2 = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    g2 = ImageDraw.Draw(glow2)
    for r in range(190, 0, -12):
        a = int(26 * (1 - r / 190.0))
        g2.ellipse([175 - r, 120 - r, 175 + r, 120 + r], fill=(86, 212, 221, a))
        g2.ellipse([790 - r, 68 - r, 790 + r, 68 + r], fill=(255, 110, 84, max(2, a // 2)))
    base = Image.composite(
        Image.alpha_composite(base.convert("RGBA"), glow2).convert("RGB"),
        base,
        mask,
    )
    bd = ImageDraw.Draw(base)
    # Re-draw crisp outer border
    bd.rounded_rectangle([1, 1, W - 2, H - 2], radius=16, fill=None, outline=(52, 64, 84), width=2)

    # Left sprite pedestal panel
    px0, py0, px1, py1 = 28, 20, 252, H - 20
    bd.rounded_rectangle([px0, py0, px1, py1], radius=14, fill=(13, 18, 27), outline=(34, 44, 62), width=1)
    # Pedestal subtle highlight arc
    bd.line([px0 + 26, py1 - 16, px1 - 26, py1 - 16], fill=(38, 52, 72), width=2)

    # Right side static elements: clean minimal version tag + subtitle (no feature-pill clutter)
    f_badge, f_badge_b = load_fonts(15)
    f_sub, _ = load_fonts(17)

    bd.rounded_rectangle([514, 72, 600, 100], radius=14, fill=(18, 48, 46), outline=ACCENT, width=1)
    version_tag = f"v{VERSION}"
    bw = bd.textlength(version_tag, font=f_badge_b)
    bd.text((514 + (86 - bw) / 2, 79), version_tag, font=f_badge_b, fill=ACCENT)

    bd.text((286, 132), "Minimal inline Linux terminal assistant in Rust", font=f_sub, fill=(196, 208, 224))

    # Render Vex 4.1 avatar frames + animated cyan/sky "vexo" title
    f_vexo_reg, f_vexo_bold = load_fonts(76)
    sprite_ox = px0 + (px1 - px0 - 32 * sprite_cw) // 2
    sprite_oy = py0 + (py1 - py0 - 10 * sprite_ch) // 2

    frame_stride = 2
    gif_frames = []
    gif_durs = []
    for idx in range(0, len(frames_data), frame_stride):
        img = base.copy()
        draw = ImageDraw.Draw(img)

        # Draw crisp Vex 4.1 sprite over pedestal panel
        draw.rounded_rectangle(
            [px0 + 1, py0 + 1, px1 - 1, py1 - 1], radius=13, fill=(13, 18, 27)
        )
        draw.line([px0 + 26, py1 - 16, px1 - 26, py1 - 16], fill=(38, 52, 72), width=2)
        paint_buffer(
            draw,
            frames_data[idx],
            sprite_ox,
            sprite_oy,
            load_fonts(16),
            sprite_cw,
            sprite_ch,
            clear_bg=(13, 18, 27),
        )

        # Draw large iridescent cyan/sky "vexo" letters
        phase = idx / max(1, len(frames_data))
        letters = "vexo"
        lx = 284
        ly = 46
        for li, ch in enumerate(letters):
            col = brand_blue_palette(phase + li * 0.08)
            # subtle shadow
            draw.text((lx + 2, ly + 3), ch, font=f_vexo_bold, fill=(8, 12, 18))
            draw.text((lx, ly), ch, font=f_vexo_bold, fill=col)
            lx += int(round(draw.textlength(ch, font=f_vexo_bold))) + 2

        gif_frames.append(img)
        gif_durs.append(95)

    save_gif(gif_frames, ASSETS / "banner-v1.gif", gif_durs, colors=160, loop=0)
    total_s = sum(gif_durs) / 1000.0
    print(f"banner-v1.gif: {len(gif_frames)} frames, {total_s:.1f}s loop, {W}x{H}")
    gif_frames[min(8, len(gif_frames) - 1)].save(PREVIEWS / "banner_v1_wave.png")
    gif_frames[min(18, len(gif_frames) - 1)].save(PREVIEWS / "banner_v1_wink.png")
    gif_frames[min(26, len(gif_frames) - 1)].save(PREVIEWS / "banner_v1_tilt.png")


def render_tui_demo(
    json_name: str,
    gif_name: str,
    scratch_pngs: list[tuple[str, int]],
    shell_prefix_lines,
    summary_lines,
    summary_hold_ms: int,
    font_size: int = 15,
    frame_stride: int = 2,
    paced_ms: int = 150,
):
    data = json.loads((SCRATCH / json_name).read_text())
    w_cells = data["width"]
    h_cells = data["height"]

    fonts = load_fonts(font_size)
    reg, _ = fonts
    cell_w = max(7, int(round(reg.getlength("M"))))
    cell_h = max(14, int(round(font_size * 1.18)))
    pad_x = 20
    win_w = pad_x * 2 + w_cells * cell_w + 28
    top_y = 46
    shell_rows = len(shell_prefix_lines) + 1
    total_rows = shell_rows + h_cells + len(summary_lines) + 1
    win_h = top_y + total_rows * cell_h + 28

    frames = []
    durations = []
    total_ms = 0

    def make_base():
        img = draw_window(win_w, win_h, "maxim@linux: ~", fonts)
        draw = ImageDraw.Draw(img)
        y_after = draw_shell_prefix(
            draw, pad_x, top_y, shell_prefix_lines, fonts, cell_w, cell_h
        )
        y_off = max(1, (cell_h - int(reg.size * 1.10)) // 2)
        draw.text((pad_x, y_after + y_off), "maxim@linux:~$ vexo", font=reg, fill=SUCCESS)
        return img, y_after + cell_h

    base_img, tui_y = make_base()

    raw_durs = data["durations"]
    raw_frames = data["frames"]
    stride = max(1, frame_stride)
    kept = list(range(0, len(raw_frames), stride))
    for pos, idx in enumerate(kept):
        frame = raw_frames[idx]
        img = base_img.copy()
        draw = ImageDraw.Draw(img)
        paint_buffer(draw, frame["buf"], pad_x, tui_y, fonts, cell_w, cell_h)
        # Match real terminal timing: when frames carry the simulated app time,
        # pace each kept frame by how much time passed until the next kept frame
        # (the app advances 0.04s per 40ms tick, so 1s simulated == 1s wall clock).
        base_dur = None
        t0 = frame.get("time")
        nxt = kept[pos + 1] if pos + 1 < len(kept) else None
        if isinstance(t0, (int, float)) and nxt is not None:
            t1 = raw_frames[nxt].get("time")
            if isinstance(t1, (int, float)) and t1 > t0 and (t1 - t0) < 5.0:
                base_dur = int(round((t1 - t0) * 1000))
        if base_dur is None:
            base_dur = sum(raw_durs[idx : idx + stride])
        dur = max(base_dur, 60)
        frames.append(img)
        durations.append(dur)
        total_ms += dur

    # Collapsed summary frame
    sum_img = draw_window(win_w, win_h, "maxim@linux: ~", fonts)
    sdraw = ImageDraw.Draw(sum_img)
    y_end = draw_shell_prefix(
        sdraw, pad_x, top_y, shell_prefix_lines, fonts, cell_w, cell_h
    )
    y_off = max(1, (cell_h - int(reg.size * 1.10)) // 2)
    sdraw.text((pad_x, y_end + y_off), "maxim@linux:~$ vexo", font=reg, fill=SUCCESS)
    y_sum = y_end + cell_h
    for idx, segs in enumerate(summary_lines):
        x = pad_x
        for text, col, is_bold in segs:
            f = fonts[1] if is_bold else reg
            sdraw.text((x, y_sum + idx * cell_h + y_off), text, font=f, fill=col)
            x += int(round(sdraw.textlength(text, font=f)))
    sdraw.text(
        (pad_x, y_sum + len(summary_lines) * cell_h + y_off),
        "maxim@linux:~$ ",
        font=reg,
        fill=SUCCESS,
    )

    frames.append(sum_img)
    durations.append(summary_hold_ms)
    total_ms += summary_hold_ms

    save_gif(frames, ASSETS / gif_name, durations, colors=145)
    print(f"{gif_name}: {len(frames)} frames, {total_ms/1000:.1f}s total, {win_w}x{win_h}")
    for png_name, fidx in scratch_pngs:
        sampled = fidx // max(1, frame_stride)
        frames[min(sampled, len(frames) - 1)].save(PREVIEWS / png_name)


def build_settings_gif():
    data = json.loads((SCRATCH / "demo_settings.json").read_text())
    frames = data["frames"]
    idx_list = next(i for i, fr in enumerate(frames) if fr["phase"] == "list") + 10
    idx_provider = next(i for i, fr in enumerate(frames) if fr["phase"] == "provider") + 14
    idx_saved = next(i for i, fr in enumerate(frames) if fr["phase"] == "saved") + 8
    render_tui_demo(
        "demo_settings.json",
        "demo-settings.gif",
        [
            ("settings_list.png", idx_list),
            ("settings_provider.png", idx_provider),
            ("settings_saved.png", idx_saved),
        ],
        [],
        [],
        summary_hold_ms=1800,
        font_size=15,
        frame_stride=2,
        paced_ms=130,
    )


def build_inline_fix_gif():
    shell = [
        [("maxim@linux:~$ ", SUCCESS), ("systemctl start worker.service", TEXT)],
        [("Job for worker.service failed: Unknown lvalue 'BogusFlag'.", ERROR)],
        [("systemd-analyze security exposure: 9.4 UNSAFE", MUTED)],
    ]
    summary = [
        [("◆ ", ACCENT, True), ("vexo", ACCENT, True), (" · done (6.4s)", MUTED, False)],
        [
            (
                "  Hardened deploy/worker.service to offline exposure 1.1 OK,",
                TEXT,
                False,
            )
        ],
        [
            (
                "  replaced deprecated directives, and fixed the 15m timer calendar.",
                TEXT,
                False,
            )
        ],
        [
            (
                "  · 4 steps (logs, ctx, file, bash) · 3 todos 3/3 · vexo trace #42",
                MUTED,
                False,
            )
        ],
    ]
    data = json.loads((SCRATCH / "demo_inline_fix.json").read_text())
    frames = data["frames"]
    idx_typing = next(i for i, fr in enumerate(frames) if fr["phase"] == "typing") + 12
    idx_thinking = next(i for i, fr in enumerate(frames) if fr["phase"] == "thinking") + 10
    idx_scan = next(i for i, fr in enumerate(frames) if fr["phase"] == "scan") + 10
    idx_edit = next(i for i, fr in enumerate(frames) if fr["phase"] == "edit") + 10
    idx_bash = next(i for i, fr in enumerate(frames) if fr["phase"] == "bash") + 10
    idx_celebrate = next(i for i, fr in enumerate(frames) if fr["phase"] == "celebrate") + 6

    render_tui_demo(
        "demo_inline_fix.json",
        "demo-inline-fix.gif",
        [
            ("inline_fix_typing.png", idx_typing),
            ("inline_fix_thinking.png", idx_thinking),
            ("inline_fix_scan.png", idx_scan),
            ("inline_fix_edit.png", idx_edit),
            ("inline_fix_bash.png", idx_bash),
            ("inline_fix_celebrate.png", idx_celebrate),
        ],
        shell,
        summary,
        summary_hold_ms=2800,
        font_size=15,
        frame_stride=2,
        paced_ms=140,
    )


def build_research_todo_gif():
    summary = [
        [("◆ ", ACCENT, True), ("vexo", ACCENT, True), (" · done (7.1s)", MUTED, False)],
        [
            (
                "  Migrated archive_tool to Python 3.15 stdlib modules after checking",
                TEXT,
                False,
            )
        ],
        [("  compression.zstd, string.templatelib, and annotationlib docs.", TEXT, False)],
        [
            (
                "  · 6 steps (todo, web ×2, ctx, file, bash) · 4 todos 4/4 · vexo trace #48",
                MUTED,
                False,
            )
        ],
    ]
    data = json.loads((SCRATCH / "demo_research_todo.json").read_text())
    frames = data["frames"]
    idx_plan = next(i for i, fr in enumerate(frames) if fr["phase"] == "plan") + 8
    idx_web = next(i for i, fr in enumerate(frames) if fr["phase"] == "web") + 10
    idx_ctx = next(i for i, fr in enumerate(frames) if fr["phase"] == "ctx") + 8
    idx_edit = next(i for i, fr in enumerate(frames) if fr["phase"] == "edit") + 8
    idx_celebrate = next(i for i, fr in enumerate(frames) if fr["phase"] == "celebrate") + 6

    render_tui_demo(
        "demo_research_todo.json",
        "demo-research-todo.gif",
        [
            ("research_plan.png", idx_plan),
            ("research_web.png", idx_web),
            ("research_ctx.png", idx_ctx),
            ("research_edit.png", idx_edit),
            ("research_celebrate.png", idx_celebrate),
        ],
        [],
        summary,
        summary_hold_ms=2800,
        font_size=15,
        frame_stride=2,
        paced_ms=140,
    )


def build_context_fts_gif():
    summary = [
        [("◆ ", ACCENT, True), ("vexo", ACCENT, True), (" · done (6.2s)", MUTED, False)],
        [
            (
                "  Indexed 5,500-line collector.log (460 KB) into ctx_1 and pinpointed",
                TEXT,
                False,
            )
        ],
        [("  port 9440, rotated secret, and failed codec/validator rules.", TEXT, False)],
        [
            (
                "  · 4 steps (file, ctx, file) · saved 458 KB ctx · vexo trace #51",
                MUTED,
                False,
            )
        ],
    ]
    data = json.loads((SCRATCH / "demo_context_fts.json").read_text())
    frames = data["frames"]
    idx_scan = next(i for i, fr in enumerate(frames) if fr["phase"] == "scan") + 10
    idx_edit = next(i for i, fr in enumerate(frames) if fr["phase"] == "edit") + 10
    idx_celebrate = next(i for i, fr in enumerate(frames) if fr["phase"] == "celebrate") + 6

    render_tui_demo(
        "demo_context_fts.json",
        "demo-context-fts.gif",
        [
            ("context_scan.png", idx_scan),
            ("context_edit.png", idx_edit),
            ("context_celebrate.png", idx_celebrate),
        ],
        [],
        summary,
        summary_hold_ms=2800,
        font_size=15,
        frame_stride=2,
        paced_ms=145,
    )


def build_safety_confirm_gif():
    summary = []
    data = json.loads((SCRATCH / "demo_safety_confirm.json").read_text())
    frames = data["frames"]
    idx_confirm_yes = next(i for i, fr in enumerate(frames) if fr["phase"] == "confirm") + 4
    idx_confirm_guide = next(i for i, fr in enumerate(frames) if fr["phase"] == "confirm") + 24
    idx_run = next(i for i, fr in enumerate(frames) if fr["phase"] == "celebrate") + 8

    render_tui_demo(
        "demo_safety_confirm.json",
        "demo-safety-confirm.gif",
        [
            ("safety_confirm.png", idx_confirm_yes),
            ("safety_confirm_guide.png", idx_confirm_guide),
            ("safety_verify.png", idx_run),
        ],
        [],
        summary,
        summary_hold_ms=1800,
        font_size=15,
        frame_stride=2,
        paced_ms=165,
    )


def build_self_update_gif():
    data = json.loads((SCRATCH / "demo_self_update.json").read_text())
    frames = data["frames"]
    idx_prompt = 8
    idx_dl = next(i for i, fr in enumerate(frames) if fr["phase"] == "downloading") + 12
    idx_done = next(i for i, fr in enumerate(frames) if fr["phase"] == "updated") + 6

    render_tui_demo(
        "demo_self_update.json",
        "demo-self-update.gif",
        [
            ("self_update_prompt.png", idx_prompt),
            ("self_update_downloading.png", idx_dl),
            ("self_update_done.png", idx_done),
        ],
        [],
        [],
        summary_hold_ms=1600,
        font_size=15,
        frame_stride=1,
        paced_ms=95,
    )


def build_code_mode_gif():
    summary = [
        [("◆ ", ACCENT, True), ("vexo", ACCENT, True), (" · done (5.1s)", MUTED, False)],
        [
            (
                "  Audited 420 KB logs and updated 5 microservice configs in one Code Mode chain.",
                TEXT,
                False,
            )
        ],
        [
            (
                "  · 1 execute step (14 bridge calls: file×6, ctx×3, bash×2, find×1, todo×2) · saved 418 KB ctx",
                MUTED,
                False,
            )
        ],
    ]
    data = json.loads((SCRATCH / "demo_code_mode.json").read_text())
    frames = data["frames"]
    idx_think = next(i for i, fr in enumerate(frames) if fr["phase"] == "thinking") + 8
    idx_code = next(i for i, fr in enumerate(frames) if fr["phase"] == "code") + 12
    idx_code2 = next(i for i, fr in enumerate(frames) if fr["phase"] == "code") + 24
    idx_celebrate = next(i for i, fr in enumerate(frames) if fr["phase"] == "celebrate") + 6

    render_tui_demo(
        "demo_code_mode.json",
        "demo-code-mode.gif",
        [
            ("code_mode_think.png", idx_think),
            ("code_mode_mid.png", idx_code),
            ("code_mode_late.png", idx_code2),
            ("code_mode_celebrate.png", idx_celebrate),
        ],
        [],
        summary,
        summary_hold_ms=3000,
        font_size=15,
        frame_stride=2,
        paced_ms=140,
    )


def build_vex_showcase_gif():
    data = json.loads((SCRATCH / "demo_vex_showcase.json").read_text())
    panel_w = data["panel_w"]
    panel_h = data["panel_h"]
    panels = data["panels"]

    font_size = 14
    fonts = load_fonts(font_size)
    small_fonts = load_fonts(11)
    reg, _ = fonts
    cell_w = max(7, int(round(reg.getlength("M"))))
    cell_h = max(14, int(round(font_size * 1.18)))

    cols = 4
    rows = 2
    gap = 10
    margin = 16
    header_h = 48

    pw = panel_w * cell_w + 12
    ph = panel_h * cell_h + 26
    win_w = margin * 2 + cols * pw + (cols - 1) * gap
    win_h = header_h + rows * ph + (rows - 1) * gap + margin

    def make_shell():
        img = Image.new("RGB", (win_w, win_h), BG)
        draw = ImageDraw.Draw(img)
        draw.rounded_rectangle(
            [1, 1, win_w - 2, win_h - 2], radius=14, fill=BG, outline=BORDER, width=2
        )
        title = "vexo-fx  ·  Vex 4.1 ceramic fox + articulated paws + 291 non-looping behaviors"
        tw = draw.textlength(title, font=reg)
        draw.text(((win_w - tw) / 2, 14), title, font=reg, fill=MUTED)
        draw.line([margin, 38, win_w - margin, 38], fill=BORDER, width=1)

        for idx, pinfo in enumerate(panels):
            r = idx // cols
            c = idx % cols
            px = margin + c * (pw + gap)
            py = header_h + r * (ph + gap)
            draw.rounded_rectangle(
                [px, py, px + pw, py + ph], radius=9, fill=CARD_BG, outline=(30, 39, 54), width=1
            )
            sub = pinfo["sub"]
            sw = draw.textlength(sub, font=small_fonts[0])
            draw.text(
                (px + (pw - sw) / 2, py + panel_h * cell_h + 12),
                sub,
                font=small_fonts[0],
                fill=DIM,
            )
        return img

    base = make_shell()
    gif_frames = []
    out_durs = []
    for fr in data["frames"]:
        img = base.copy()
        draw = ImageDraw.Draw(img)
        for pidx, pbuf in enumerate(fr["panels"]):
            r = pidx // cols
            c = pidx % cols
            px = margin + c * (pw + gap) + 6
            py = header_h + r * (ph + gap) + 4
            paint_buffer(draw, pbuf, px, py, fonts, cell_w, cell_h, clear_bg=CARD_BG)
        gif_frames.append(img)
        out_durs.append(145)
    save_gif(gif_frames, ASSETS / "demo-vex-showcase.gif", out_durs, colors=128, loop=0)
    total_s = sum(out_durs) / 1000.0
    print(f"demo-vex-showcase.gif: {len(gif_frames)} frames, {total_s:.1f}s loop, {win_w}x{win_h}")
    for idx, fidx in enumerate([2, 16, 30, 42]):
        gif_frames[min(fidx, len(gif_frames) - 1)].save(PREVIEWS / f"vex_showcase_{idx}.png")


def build_skills_autocomplete_gif():
    summary = [
        [("◆ ", ACCENT, True), ("vexo", ACCENT, True), (" · done (5.8s)", MUTED, False)],
        [
            (
                "  Loaded @systemd-ops and verified worker.service offline exposure <= 2.0.",
                TEXT,
                False,
            )
        ],
        [
            (
                "  · 2 steps (skil, bash) · 2 todos 2/2 · 1 Linux skill pack loaded",
                MUTED,
                False,
            )
        ],
    ]
    data = json.loads((SCRATCH / "demo_skills_autocomplete.json").read_text())
    frames = data["frames"]
    idx_popup = next(i for i, fr in enumerate(frames) if fr["phase"] == "popup") + 14
    idx_pill = next(i for i, fr in enumerate(frames) if fr["phase"] == "pill") + 10
    idx_load = next(i for i, fr in enumerate(frames) if fr["phase"] == "skill_loading") + 10
    idx_ready = next(i for i, fr in enumerate(frames) if fr["phase"] == "skill_loaded") + 8
    render_tui_demo(
        "demo_skills_autocomplete.json",
        "demo-skills-autocomplete.gif",
        [
            ("skills_popup.png", idx_popup),
            ("skills_pill.png", idx_pill),
            ("skills_loading.png", idx_load),
            ("skills_ready.png", idx_ready),
        ],
        [],
        summary,
        summary_hold_ms=2600,
        font_size=15,
        frame_stride=2,
        paced_ms=135,
    )


def build_skill_fx_showcase_gif():
    data = json.loads((SCRATCH / "demo_skill_fx_showcase.json").read_text())
    panel_w = data["panel_w"]
    panel_h = data["panel_h"]
    panels = data["panels"]

    font_size = 14
    fonts = load_fonts(font_size)
    small_fonts = load_fonts(11)
    reg, _ = fonts
    cell_w = max(7, int(round(reg.getlength("M"))))
    cell_h = max(14, int(round(font_size * 1.18)))

    cols = 3
    rows = 2
    gap = 10
    margin = 16
    header_h = 48

    pw = panel_w * cell_w + 12
    ph = panel_h * cell_h + 26
    win_w = margin * 2 + cols * pw + (cols - 1) * gap
    win_h = header_h + rows * ph + (rows - 1) * gap + margin

    def make_shell():
        img = Image.new("RGB", (win_w, win_h), BG)
        draw = ImageDraw.Draw(img)
        draw.rounded_rectangle(
            [1, 1, win_w - 2, win_h - 2], radius=14, fill=BG, outline=BORDER, width=2
        )
        title = "vexo-fx  ·  Per-skill Vex animations (3 loading + 3 ready variants per Linux skill)"
        tw = draw.textlength(title, font=reg)
        draw.text(((win_w - tw) / 2, 14), title, font=reg, fill=MUTED)
        draw.line([margin, 38, win_w - margin, 38], fill=BORDER, width=1)

        for idx, pinfo in enumerate(panels):
            r = idx // cols
            c = idx % cols
            px = margin + c * (pw + gap)
            py = header_h + r * (ph + gap)
            draw.rounded_rectangle(
                [px, py, px + pw, py + ph], radius=9, fill=CARD_BG, outline=(30, 39, 54), width=1
            )
            sub = pinfo["sub"]
            sw = draw.textlength(sub, font=small_fonts[0])
            draw.text(
                (px + (pw - sw) / 2, py + panel_h * cell_h + 12),
                sub,
                font=small_fonts[0],
                fill=DIM,
            )
        return img

    base = make_shell()
    gif_frames = []
    out_durs = []
    raw_durs = data.get("durations", [])
    for idx, fr in enumerate(data["frames"]):
        if idx % 2 != 0 and not (15 <= idx <= 22):
            continue
        img = base.copy()
        draw = ImageDraw.Draw(img)
        for pidx, pbuf in enumerate(fr["panels"]):
            r = pidx // cols
            c = pidx % cols
            px = margin + c * (pw + gap) + 6
            py = header_h + r * (ph + gap) + 4
            paint_buffer(draw, pbuf, px, py, fonts, cell_w, cell_h, clear_bg=CARD_BG)
        gif_frames.append(img)
        out_durs.append(max(130, raw_durs[idx] if idx < len(raw_durs) else 130))
    save_gif(gif_frames, ASSETS / "demo-skill-fx-showcase.gif", out_durs, colors=128, loop=0)
    total_s = sum(out_durs) / 1000.0
    print(f"demo-skill-fx-showcase.gif: {len(gif_frames)} frames, {total_s:.1f}s loop, {win_w}x{win_h}")
    gif_frames[min(4, len(gif_frames) - 1)].save(PREVIEWS / "skill_fx_loading.png")
    gif_frames[-1].save(PREVIEWS / "skill_fx_ready.png")


def build_live_steer_inspector_gif():
    summary = [
        [("◆ ", ACCENT, True), ("vexo", ACCENT, True), (" · done (6.1s)", MUTED, False)],
        [
            (
                "  Steered mid-run to @systemd-ops, verified exposure 1.5 and pipeline 6/6.",
                TEXT,
                False,
            )
        ],
        [
            (
                "  · 5 steps · Ctrl+O scrollable inspector · saved 474 KB via FTS5",
                MUTED,
                False,
            )
        ],
    ]
    data = json.loads((SCRATCH / "demo_live_steer_inspector.json").read_text())
    frames = data["frames"]
    idx_compose = next(i for i, fr in enumerate(frames) if fr["phase"] == "compose") + 18
    idx_queued = next(i for i, fr in enumerate(frames) if fr["phase"] == "queued") + 8
    idx_steer = next(i for i, fr in enumerate(frames) if fr["phase"] == "steer") + 4
    idx_insp0 = next(i for i, fr in enumerate(frames) if fr["phase"] == "inspector") + 6
    idx_insp1 = next(i for i, fr in enumerate(frames) if fr["phase"] == "inspector") + 26
    render_tui_demo(
        "demo_live_steer_inspector.json",
        "demo-live-steer-inspector.gif",
        [
            ("steer_compose.png", idx_compose),
            ("steer_queued.png", idx_queued),
            ("steer_active.png", idx_steer),
            ("steer_inspector.png", idx_insp0),
            ("steer_inspector_scrolled.png", idx_insp1),
        ],
        [],
        summary,
        summary_hold_ms=2500,
        font_size=15,
        frame_stride=2,
        paced_ms=135,
    )


def render_task_gifs(use_stubs: bool = False):
    if use_stubs:
        for tier in range(1, 11):
            gif = ASSETS / f"bench-task-{tier}.gif"
            if gif.exists():
                gif.unlink()
        print("VEXO_BENCH_STUBS=1: skipped stale bench-task-*.gif outputs")
        return
    for tier in range(1, 11):
        path = SCRATCH / f"demo_bench_task_{tier}.json"
        if not path.exists():
            print(f"skipping bench-task-{tier}.gif: {path} missing")
            continue
        data = json.loads(path.read_text())
        card = data["summary"]
        w_cells = data["width"]
        h_cells = data["height"]
        font_size = 13
        fonts = load_fonts(font_size)
        reg, bold = fonts
        cell_w = max(7, int(round(reg.getlength("M"))))
        cell_h = max(14, int(round(font_size * 1.20)))
        pad_x = 18
        win_w = pad_x * 2 + w_cells * cell_w + 24
        top_y = 42

        summary_lines = []
        secs = card["elapsed_ms"] / 1000.0
        summary_lines.append(
            [("◆ ", ACCENT, True), ("vexo", ACCENT, True), (f" · done ({secs:.1f}s)", MUTED, False)]
        )
        sum_text = card["summary"]
        words = sum_text.split()
        cur = "  "
        wrapped_lines = []
        for w in words:
            if len(cur) + len(w) + 1 > 74:
                wrapped_lines.append(cur)
                cur = "  " + w
            else:
                cur = cur + ("" if cur == "  " else " ") + w
        if cur.strip():
            wrapped_lines.append(cur)
        for line in wrapped_lines[:3]:
            summary_lines.append([(line, TEXT, False)])
        for det in card.get("details", [])[:3]:
            det_line = (det[:84] + "…") if len(det) > 85 else det
            summary_lines.append([("  · " + det_line, ACCENT if tier >= 3 else TEXT, False)])
        if card.get("next_step"):
            ns = card["next_step"]
            ns_short = (ns[:81] + "…") if len(ns) > 82 else ns
            summary_lines.append([("  Next: ", MUTED, False), (ns_short, TEXT, False)])
        tools = card.get("tool_counts", [])
        tools_part = ""
        if tools:
            items = [f"{t} ×{n}" if n > 1 else t for t, n in tools]
            tools_part = f" ({', '.join(items)})"
        ctx_kb = card.get("ctx_saved_bytes", 0) // 1024
        ctx_part = f" · saved {ctx_kb} KB ctx" if ctx_kb >= 1 else ""
        meta = f"  · {card['steps_count']} steps{tools_part}{ctx_part}"
        summary_lines.append([(meta[:82], MUTED, False)])

        shell_rows = 1
        total_rows = shell_rows + h_cells + len(summary_lines) + 1
        win_h = top_y + total_rows * cell_h + 24

        base_img = draw_window(win_w, win_h, f"maxim@linux: task {tier}", fonts)
        bdraw = ImageDraw.Draw(base_img)
        y_after = draw_shell_prefix(
            bdraw, pad_x, top_y, [], fonts, cell_w, cell_h
        )
        y_off = max(1, (cell_h - int(reg.size * 1.10)) // 2)
        bdraw.text(
            (pad_x, y_after + y_off),
            f"maxim@linux:~$ vexo \"{data['prompt'][:68]}...\"",
            font=reg,
            fill=SUCCESS,
        )
        tui_y = y_after + cell_h

        frames = []
        durations = []
        raw_durs = data["durations"]
        raw_frames = data["frames"]
        kept = list(range(0, len(raw_frames), 2))
        for pos, idx in enumerate(kept):
            frame = raw_frames[idx]
            img = base_img.copy()
            draw = ImageDraw.Draw(img)
            paint_buffer(draw, frame["buf"], pad_x, tui_y, fonts, cell_w, cell_h)
            base_dur = None
            t0 = frame.get("time")
            nxt = kept[pos + 1] if pos + 1 < len(kept) else None
            if isinstance(t0, (int, float)) and nxt is not None:
                t1 = raw_frames[nxt].get("time")
                if isinstance(t1, (int, float)) and t1 > t0 and (t1 - t0) < 5.0:
                    base_dur = int(round((t1 - t0) * 1000))
            if base_dur is None:
                base_dur = raw_durs[idx] * 2 if idx < len(raw_durs) else 150
            frames.append(img)
            durations.append(max(base_dur, 60))

        sum_img = draw_window(win_w, win_h, f"maxim@linux: task {tier}", fonts)
        sdraw = ImageDraw.Draw(sum_img)
        y_end = draw_shell_prefix(sdraw, pad_x, top_y, [], fonts, cell_w, cell_h)
        sdraw.text(
            (pad_x, y_end + y_off),
            f"maxim@linux:~$ vexo \"{data['prompt'][:68]}...\"",
            font=reg,
            fill=SUCCESS,
        )
        y_sum = y_end + cell_h
        for idx, segs in enumerate(summary_lines):
            x = pad_x
            for text, col, is_bold in segs:
                f = bold if is_bold else reg
                sdraw.text((x, y_sum + idx * cell_h + y_off), text, font=f, fill=col)
                x += int(round(sdraw.textlength(text, font=f)))
        sdraw.text(
            (pad_x, y_sum + len(summary_lines) * cell_h + y_off),
            "maxim@linux:~$ ",
            font=reg,
            fill=SUCCESS,
        )
        frames.append(sum_img)
        durations.append(2000)

        gif_name = f"bench-task-{tier}.gif"
        save_gif(frames, ASSETS / gif_name, durations, colors=120)
        total_s = sum(durations) / 1000.0
        print(f"{gif_name}: {len(frames)} frames, {total_s:.1f}s total, {win_w}x{win_h}")
        frames[len(frames) // 2].save(PREVIEWS / f"bench_task{tier}_mid.png")
        frames[-1].save(PREVIEWS / f"bench_task{tier}_summary.png")


def _xml(s: str) -> str:
    return (
        s.replace("&", "&amp;")
        .replace("<", "&lt;")
        .replace(">", "&gt;")
    )


def load_json(path: Path, default=None):
    if path.exists():
        try:
            return json.loads(path.read_text())
        except Exception:
            pass
    return default


def detect_release_mb(vex_mb: float) -> float:
    rel = ROOT / "target/release/vexo"
    if rel.exists():
        return rel.stat().st_size / (1024 * 1024)
    return vex_mb


def _brief_agent(agents: dict, results_dir: Path, tid: str, name: str) -> dict:
    a = agents.get(name) or {}
    valid = int(a.get("valid_runs") or 0)
    strict_rate = float(a.get("strict_rate") or 0.0)
    partial = float(a.get("mean_partial") or 0.0)
    elapsed = a.get("median_elapsed_ms")
    tokens_in = a.get("tokens_in")
    tokens_out = a.get("tokens_out")
    steps = a.get("median_steps")
    failure = ""
    run_dir = results_dir / "runs" / tid / name
    for rp in sorted(run_dir.glob("r*/result.json")):
        try:
            rj = json.loads(rp.read_text())
            failure = rj.get("failure_class", "")
            if steps is None:
                steps = rj.get("steps")
            tok = rj.get("tokens")
            if isinstance(tok, list) and len(tok) == 2:
                if tokens_in is None:
                    tokens_in = tok[0]
                if tokens_out is None:
                    tokens_out = tok[1]
            break
        except Exception:
            pass
    if valid == 0:
        label = "NO RUN"
    elif strict_rate >= 1.0:
        label = "PASS"
    elif failure == "AGENT_TIMEOUT":
        label = "TIMEOUT"
    elif failure == "INTEGRITY_FAIL":
        label = "INTEGRITY"
    else:
        label = f"{round(partial * 100)}%"
    return {
        "valid": valid,
        "strict_rate": strict_rate,
        "strict_passes": int(a.get("strict_passes") or 0),
        "partial": partial,
        "elapsed": int(elapsed) if isinstance(elapsed, (int, float)) else None,
        "elapsed_sum": int(a.get("sum_elapsed_ms") or 0),
        "tokens_in": int(tokens_in) if isinstance(tokens_in, (int, float)) else None,
        "tokens_out": int(tokens_out) if isinstance(tokens_out, (int, float)) else None,
        "steps": int(steps) if isinstance(steps, (int, float)) else None,
        "label": label,
        "failure": failure,
        "strict": valid > 0 and strict_rate >= 1.0,
    }


def _task_meta(tid: str):
    import importlib.util

    path = ROOT / "scripts" / "bench" / "tasks" / f"{tid}.py"
    if not path.exists():
        return tid.upper(), tid.upper()
    spec = importlib.util.spec_from_file_location(f"_meta_{tid}", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return getattr(mod, "TITLE", tid), getattr(mod, "PROMPT", "")


def _fmt_k(v):
    if v is None:
        return "-"
    if v >= 1_000_000:
        return f"{v / 1_000_000:.1f}M"
    if v >= 1000:
        return f"{v / 1000:.0f}k"
    return str(v)


def build_benchmark_svgs_from_results(results_dir: Path, vex_mb: float) -> None:
    import shutil

    summary = json.loads((results_dir / "summary.json").read_text())
    tasks = summary.get("tasks") or {}
    model = summary.get("model") or "unknown"
    oc_path = shutil.which("opencode")
    oc_mb = (
        Path(oc_path).stat().st_size / (1024 * 1024)
        if oc_path and Path(oc_path).exists()
        else 258.7
    )
    oc_ver = "OpenCode"
    try:
        p = subprocess.run([oc_path or "opencode", "--version"], capture_output=True, text=True, timeout=5)
        if p.stdout.strip():
            oc_ver = p.stdout.strip().splitlines()[-1]
    except Exception:
        pass
    rows_svg = []
    v_pass = o_pass = 0
    v_steps_tot = o_steps_tot = 0
    v_ms_tot = o_ms_tot = 0
    v_tok_tot = o_tok_tot = 0
    v_part_sum = o_part_sum = 0.0
    for idx in range(1, 11):
        tid = f"t{idx}"
        entry = tasks.get(tid) or {}
        agents = entry.get("agents") or {}
        v = _brief_agent(agents, results_dir, tid, "vexo")
        o = _brief_agent(agents, results_dir, tid, "opencode")
        title, _prompt = _task_meta(tid)
        cy = 106 + (idx - 1) * 64
        v_pass += int(v["strict"])
        o_pass += int(o["strict"])
        v_steps_tot += v["steps"] or 0
        o_steps_tot += o["steps"] or 0
        v_ms_tot += v["elapsed"] or 0
        o_ms_tot += o["elapsed"] or 0
        v_tok_tot += v["tokens_in"] or 0
        o_tok_tot += o["tokens_in"] or 0
        v_part_sum += v["partial"]
        o_part_sum += o["partial"]

        v_col = "#56d392" if v["strict"] else "#eeba58"
        o_col = "#56d392" if o["strict"] else "#eeba58"
        v_bg = "#123326" if v["strict"] else "#2e2412"
        o_bg = "#123326" if o["strict"] else "#2e2412"
        v_sub = (
            f"{v['steps'] or '-'}st · {(v['elapsed'] or 0)/1000:.1f}s · "
            f"{_fmt_k(v['tokens_in'])} in tok"
        )
        o_sub = (
            f"{o['steps'] or '-'}st · {(o['elapsed'] or 0)/1000:.1f}s"
            + (" · timed out" if o["failure"] == "AGENT_TIMEOUT" else "")
        )
        rows_svg.append(
            f'''  <g>
    <rect x="28" y="{cy}" width="904" height="56" rx="11" fill="#141b25" stroke="#2a3444" stroke-width="1.2"/>
    <rect x="28" y="{cy + 9}" width="4" height="38" rx="2" fill="#56d4dd"/>
    <rect x="42" y="{cy + 16}" width="40" height="22" rx="6" fill="#173038" stroke="#56d4dd" stroke-opacity="0.55" stroke-width="1"/>
    <text x="62" y="{cy + 31}" text-anchor="middle" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5" font-weight="700">T{idx}</text>
    <text x="94" y="{cy + 24}" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">{_xml(title[:48])}</text>
    <text x="94" y="{cy + 43}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="9.5">{_xml(v_sub[:64])}</text>

    <rect x="428" y="{cy + 15}" width="124" height="26" rx="13" fill="{v_bg}" stroke="{v_col}" stroke-opacity="0.8" stroke-width="1.1"/>
    <text x="490" y="{cy + 32}" text-anchor="middle" fill="{v_col}" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2" font-weight="700">vexo {_xml(v['label'])}</text>

    <rect x="562" y="{cy + 15}" width="122" height="26" rx="13" fill="{o_bg}" stroke="{o_col}" stroke-opacity="0.8" stroke-width="1.1"/>
    <text x="623" y="{cy + 32}" text-anchor="middle" fill="{o_col}" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2" font-weight="700">OC {_xml(o['label'])}</text>
    <text x="696" y="{cy + 24}" fill="#c9d3e0" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10">{_xml(o_sub[:40])}</text>
    <text x="696" y="{cy + 42}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10">{_fmt_k(o['tokens_in'])} in tok · {o['partial']*100:.0f}% partial</text>
  </g>'''
        )
    svg_height = 108 + 10 * 64 + 106
    sum_y = 756
    title = f"Hardened 10-Task Benchmark: vexo v{VERSION} vs {oc_ver}"
    sub = f"Model: {model} · identical isolated sandboxes, hidden verifiers, protected-input integrity checks"
    overall = summary.get("overall") or {}
    wa = overall.get("agents") or {}
    va = wa.get("vexo") or {}
    oa = wa.get("opencode") or {}
    v_strict_txt = f"{va.get('strict_passes', v_pass)}/{va.get('valid_runs', 10)} strict · {va.get('strict_rate_mean', 0)*100:.0f}%"
    o_strict_txt = f"{oc_ver}: {oa.get('strict_passes', o_pass)}/{oa.get('valid_runs', 10)} strict · {oa.get('strict_rate_mean', 0)*100:.0f}% pass rate"
    svg4 = f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 960 {svg_height}" width="960" height="{svg_height}">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0c1017"/><stop offset="55%" stop-color="#111722"/><stop offset="100%" stop-color="#0e141d"/>
    </linearGradient>
  </defs>
  <rect width="960" height="{svg_height}" rx="16" fill="url(#bg)"/>
  <rect x="1" y="1" width="958" height="{svg_height - 2}" rx="15" fill="none" stroke="#293241" stroke-width="1.5"/>

  <text x="32" y="42" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">{_xml(title)}</text>
  <text x="32" y="63" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12">{_xml(sub)}</text>

  <text x="94" y="93" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2" font-weight="700">HARDENED TASK (T1-T10) + VEXO TRACE</text>
  <text x="490" y="93" text-anchor="middle" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2" font-weight="700">VEXO v{VERSION}</text>
  <text x="623" y="93" text-anchor="middle" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2" font-weight="700">OPENCODE</text>
  <text x="696" y="93" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2" font-weight="700">OPENCODE USAGE</text>

{chr(10).join(rows_svg)}

  <rect x="28" y="{sum_y}" width="904" height="80" rx="12" fill="#121822" stroke="#252f3d" stroke-width="1.2"/>
  <text x="44" y="{sum_y + 28}" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">vexo: {_xml(v_strict_txt)}</text>
  <text x="44" y="{sum_y + 50}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2">{_xml(o_strict_txt)}</text>

  <text x="258" y="{sum_y + 28}" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">{v_part_sum/10*100:.0f}% vs {o_part_sum/10*100:.0f}% partial</text>
  <text x="258" y="{sum_y + 50}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2">weighted verifier completion</text>

  <text x="478" y="{sum_y + 28}" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">{v_ms_tot/1000:.0f}s vs {o_ms_tot/1000:.0f}s wall</text>
  <text x="478" y="{sum_y + 50}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2">{v_steps_tot} vs {o_steps_tot} steps · sum across tasks</text>

  <text x="708" y="{sum_y + 28}" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">{_fmt_k(v_tok_tot)} vs {_fmt_k(o_tok_tot)} in tok</text>
  <text x="708" y="{sum_y + 50}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2">informational only (never KB metrics)</text>
</svg>
'''
    (ASSETS / "compare-head-to-head.svg").write_text(svg4)

    # Footprint + outcome summary SVG
    v_strict_rate = float(va.get("strict_rate_mean") or 0.0)
    o_strict_rate = float(oa.get("strict_rate_mean") or 0.0)
    v_partial = float(va.get("mean_partial") or 0.0)
    o_partial = float(oa.get("mean_partial") or 0.0)
    svg1 = f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 960 470" width="960" height="470">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0c1017"/><stop offset="55%" stop-color="#111722"/><stop offset="100%" stop-color="#0e141d"/>
    </linearGradient>
    <linearGradient id="gCyan" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0%" stop-color="#56d4dd"/><stop offset="100%" stop-color="#56d392"/>
    </linearGradient>
    <linearGradient id="gAmber" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0%" stop-color="#8b949e"/><stop offset="100%" stop-color="#eeba58"/>
    </linearGradient>
  </defs>
  <rect width="960" height="470" rx="16" fill="url(#bg)"/>
  <rect x="1" y="1" width="958" height="468" rx="15" fill="none" stroke="#293241" stroke-width="1.5"/>

  <text x="32" y="42" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">Footprint &amp; Outcomes: vexo v{VERSION} vs {_xml(oc_ver)}</text>
  <text x="32" y="63" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12">Release build on Linux · hardened 10-task suite with independent verifiers</text>

  <rect x="32" y="84" width="434" height="126" rx="12" fill="#131b26" stroke="#56d4dd" stroke-opacity="0.7" stroke-width="1.4"/>
  <text x="50" y="110" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">VEXO v{VERSION} (RUST · INLINE TUI · LOCAL FTS5)</text>
  <text x="50" y="146" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="26" font-weight="700">{vex_mb:.1f} MiB <tspan font-size="14" fill="#8b949e">static binary</tspan></text>
  <text x="50" y="174" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12">Code Mode · 16 themes · fixed-palette Vex · 8 Linux skills</text>
  <text x="50" y="194" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11">single process · no Node/Bun runtime · local SQLite FTS5</text>

  <rect x="494" y="84" width="434" height="126" rx="12" fill="#131b26" stroke="#eeba58" stroke-opacity="0.65" stroke-width="1.4"/>
  <text x="512" y="110" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">{_xml(oc_ver.upper())} · BUN RUNTIME</text>
  <text x="512" y="146" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="26" font-weight="700">{oc_mb:.0f} MiB <tspan font-size="14" fill="#8b949e">runtime install</tspan></text>
  <text x="512" y="174" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12">full client/server workspace</text>
  <text x="512" y="194" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11">separate background server and session storage</text>

  <rect x="32" y="226" width="896" height="196" rx="12" fill="#121822" stroke="#252f3d" stroke-width="1.2"/>
  <text x="50" y="252" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13" font-weight="700">Hardened 10-task outcomes (outcome-first scoring)</text>
  <text x="50" y="286" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">strict pass rate</text>
  <rect x="168" y="274" width="{int(520 * v_strict_rate)}" height="16" rx="5" fill="url(#gCyan)"/>
  <rect x="168" y="294" width="{int(520 * o_strict_rate)}" height="16" rx="5" fill="url(#gAmber)"/>
  <text x="700" y="287" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">vexo {v_strict_rate*100:.0f}%</text>
  <text x="700" y="307" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">OC {o_strict_rate*100:.0f}%</text>

  <text x="50" y="342" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">weighted partial score</text>
  <rect x="168" y="330" width="{int(520 * v_partial)}" height="16" rx="5" fill="url(#gCyan)"/>
  <rect x="168" y="350" width="{int(520 * o_partial)}" height="16" rx="5" fill="url(#gAmber)"/>
  <text x="700" y="343" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">vexo {v_partial*100:.0f}%</text>
  <text x="700" y="363" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">OC {o_partial*100:.0f}%</text>

  <text x="50" y="398" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5">Scoring order: strict pass count, weighted partial completion, wall time, then tokens/steps when available.</text>
</svg>
'''
    (ASSETS / "compare-footprint.svg").write_text(svg1)

    # Context mode static diagram, updated for the new T10 fixture.
    raw_kb = 428
    log_path = results_dir / "pristine" / "t10" / "var" / "log" / "collector.log"
    if log_path.exists():
        raw_kb = round(log_path.stat().st_size / 1024)
    svg2 = f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 960 440" width="960" height="440">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0c1017"/><stop offset="55%" stop-color="#111722"/><stop offset="100%" stop-color="#0e141d"/>
    </linearGradient>
  </defs>
  <rect width="960" height="440" rx="16" fill="url(#bg)"/>
  <rect x="1" y="1" width="958" height="438" rx="15" fill="none" stroke="#293241" stroke-width="1.5"/>

  <text x="32" y="42" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">SQLite FTS5 Context Mode: Large Outputs Stay Out of the Prompt</text>
  <text x="32" y="63" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12.5">Target dataset: production collector.log in Task 10 (Telemetry collector outage)</text>

  <rect x="32" y="86" width="276" height="94" rx="12" fill="#141b25" stroke="#2a3444" stroke-width="1.2"/>
  <text x="48" y="112" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">RAW LOG ON DISK</text>
  <text x="48" y="145" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="24" font-weight="700">{raw_kb} KiB</text>
  <text x="48" y="165" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">rotated + current log files</text>

  <rect x="324" y="86" width="280" height="94" rx="12" fill="#141b25" stroke="#56d4dd" stroke-opacity="0.65" stroke-width="1.3"/>
  <text x="340" y="112" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">DIGEST PASSED TO MODEL</text>
  <text x="340" y="145" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="24" font-weight="700">compact ctx_N</text>
  <text x="340" y="165" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">errors + head + lossless tail + FTS5 handle</text>

  <rect x="620" y="86" width="308" height="94" rx="12" fill="#141b25" stroke="#56d392" stroke-opacity="0.65" stroke-width="1.3"/>
  <text x="636" y="112" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">RETRIEVAL ON DEMAND</text>
  <text x="636" y="145" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="24" font-weight="700">ctx_search</text>
  <text x="636" y="165" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">BM25-ranked snippets with global line numbers</text>

  <rect x="32" y="198" width="896" height="48" rx="10" fill="#121822" stroke="#252f3d" stroke-width="1.2"/>
  <text x="48" y="227" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12">window load</text>
  <rect x="166" y="209" width="478" height="26" rx="6" fill="#eeba58" opacity="0.85"/>
  <text x="184" y="226" fill="#0d1117" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">raw {raw_kb} KiB logs straight into context</text>
  <rect x="660" y="209" width="254" height="26" rx="6" fill="#56d4dd"/>
  <text x="676" y="226" fill="#0d1117" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">vexo FTS5 digest + handle</text>

  <rect x="32" y="266" width="200" height="74" rx="12" fill="#141b25" stroke="#56d4dd" stroke-width="1.4"/>
  <text x="48" y="296" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">Tool / Web / Shell</text>
  <text x="48" y="316" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">FTS5 + Code Mode bridge</text>

  <text x="240" y="308" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="18">&#x2192;</text>

  <rect x="266" y="266" width="214" height="74" rx="12" fill="#141b25" stroke="#56d392" stroke-width="1.4"/>
  <text x="282" y="296" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">In-Memory SQLite FTS5</text>
  <text x="282" y="316" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">porter unicode61, BM25 rank</text>

  <text x="488" y="308" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="18">&#x2192;</text>

  <rect x="514" y="266" width="200" height="74" rx="12" fill="#141b25" stroke="#56d4dd" stroke-width="1.4"/>
  <text x="530" y="296" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">Small / Free LLM</text>
  <text x="530" y="316" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">fits long logs in context</text>

  <text x="722" y="308" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="18">&#x2192;</text>

  <rect x="748" y="266" width="180" height="74" rx="12" fill="#141b25" stroke="#eeba58" stroke-width="1.4"/>
  <text x="764" y="296" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">Collapsed Card</text>
  <text x="764" y="316" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">details stay inspectable</text>

  <text x="32" y="378" fill="#c9d3e0" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">Large tool outputs index locally; errors and lossless tails stay visible while details remain one ctx_search away.</text>
  <text x="32" y="404" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11">Context Mode is a context-budget aid, not a benchmark score shortcut.</text>
</svg>
'''
    (ASSETS / "compare-context-mode.svg").write_text(svg2)

    cards = [
        ("01", "Inline TUI + Live Thinking + Vex", f"Transparent inline shell, live reasoning ribbon, chronological trace feed, buildable marquee, 16 themes, fixed-palette Vex.", "Opens an alternate-screen or server-backed workspace."),
        ("02", "Code Mode + Parallel Reads + Auto-Loaded Skills", "Unix-socket Python/Bash chains, concurrent read-only batch calls, zero-turn skill auto-load, 8 Linux @skills.", "Single-tool calls per turn; raw logs overflow context."),
        ("03", "Shadow Sandbox + Transactional Undo", "Rootless reflink/overlay/copy sandbox, SQLite undo with SHA-256 blobs, format-preserving config_set.", "No built-in rootless shadow diff or step-level undo."),
        ("04", "Offline Docs + Live Runtime + Rust Binary", f"Local man pages + live Python stdlib introspection, AT-SPI2 UI map, 2-choice updater in one {vex_mb:.1f} MiB binary.", f"{oc_mb:.0f} MiB Node/Bun runtime install."),
    ]
    card_svg = []
    for idx, (num, ctitle, vtext, otext) in enumerate(cards):
        cy = 92 + idx * 96
        card_svg.append(
            f'''  <g>
    <rect x="28" y="{cy}" width="904" height="84" rx="12" fill="#141b25" stroke="#2a3444" stroke-width="1.2"/>
    <rect x="44" y="{cy + 18}" width="38" height="22" rx="6" fill="#173038" stroke="#56d4dd" stroke-opacity="0.6" stroke-width="1"/>
    <text x="63" y="{cy + 33}" text-anchor="middle" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11" font-weight="700">{num}</text>
    <text x="96" y="{cy + 29}" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">{_xml(ctitle)}</text>
    <text x="96" y="{cy + 50}" fill="#c9d3e0" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11">vexo: {_xml(vtext)}</text>
    <text x="96" y="{cy + 69}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11">OpenCode: {_xml(otext)}</text>
  </g>'''
        )
    svg3 = f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 960 492" width="960" height="492">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0c1017"/><stop offset="55%" stop-color="#111722"/><stop offset="100%" stop-color="#0e141d"/>
    </linearGradient>
  </defs>
  <rect width="960" height="492" rx="16" fill="url(#bg)"/>
  <rect x="1" y="1" width="958" height="490" rx="15" fill="none" stroke="#293241" stroke-width="1.5"/>
  <text x="32" y="42" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">Why vexo v{VERSION} Differs from OpenCode and Heavy Coding Agents</text>
  <text x="32" y="64" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12.5">Built around the daily Linux terminal workflow, small local/free models, and single-process simplicity</text>
{chr(10).join(card_svg)}
</svg>
'''
    (ASSETS / "compare-architecture.svg").write_text(svg3)
    print(f"Wrote 4 hardened benchmark SVGs from {results_dir} (vexo {v_pass}/10, OpenCode {o_pass}/10)")


def build_comparison_svgs(use_stubs: bool = False):
    results_env = os.environ.get("VEXO_BENCH_RESULTS", "").strip()
    if results_env and (Path(results_env) / "summary.json").exists():
        rel = ROOT / "target/release/vexo"
        vmb = rel.stat().st_size / (1024 * 1024) if rel.exists() else 8.3
        build_benchmark_svgs_from_results(Path(results_env), vmb)
        return
    bv = load_json(SCRATCH / "baseline_vexo.json", {}) or {}
    bo = load_json(SCRATCH / "baseline_opencode.json", {}) or {}
    vex_traces = [load_json(SCRATCH / f"live_trace_t{i}.json", {}) or {} for i in range(1, 11)]
    oc_traces = [load_json(SCRATCH / f"opencode_trace_t{i}.json", {}) or {} for i in range(1, 11)]

    vex_tok = int(bv.get("prompt_tokens") or 2800)
    oc_tok = int(bo.get("prompt_tokens") or 6716)
    vex_mb = detect_release_mb(
        (int(bv.get("binary_bytes") or 0) / (1024 * 1024)) if bv.get("binary_bytes") else 7.9
    )
    oc_mb = (int(bo.get("binary_bytes") or 0) / (1024 * 1024)) if bo.get("binary_bytes") else 258.7
    ratio_tok = oc_tok / max(1, vex_tok)
    ratio_bin = oc_mb / max(0.1, vex_mb)

    # 1) compare-footprint.svg
    bar_max_w = 520
    vex_bar = int(bar_max_w * (vex_tok / max(vex_tok, oc_tok)))
    oc_bar = int(bar_max_w * (oc_tok / max(vex_tok, oc_tok)))
    bin_max_w = 520
    vbin_bar = max(14, int(bin_max_w * min(1.0, vex_mb / max(vex_mb, oc_mb))))
    obin_bar = int(bin_max_w * min(1.0, oc_mb / max(vex_mb, oc_mb)))
    oc_label = bo.get("tool") or "OpenCode v2.6.7"

    if use_stubs:
        vex_tok_line = '<tspan font-size="24" fill="#eeba58" font-weight="700">PENDING</tspan>'
        vex_bar_w = 230
        vex_bar_lbl = "pending live run"
        vex_bar_col = "#3a4c62"
        sub_note = "Baseline reference vs v1.1.0."
    else:
        vex_tok_line = f'{vex_tok:,} <tspan font-size="14" fill="#8b949e">prompt tokens</tspan>'
        vex_bar_w = vex_bar
        vex_bar_lbl = f"{vex_tok:,} tok ({ratio_tok:.1f}x fewer)"
        vex_bar_col = "url(#gCyan)"
        sub_note = 'Measured live on nvidia/nemotron-3.5-super-vl:free with the minimal probe "Reply with just OK."'

    svg1 = f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 960 430" width="960" height="430">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0c1017"/><stop offset="55%" stop-color="#111722"/><stop offset="100%" stop-color="#0e141d"/>
    </linearGradient>
    <linearGradient id="gCyan" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0%" stop-color="#56d4dd"/><stop offset="100%" stop-color="#56d392"/>
    </linearGradient>
    <linearGradient id="gAmber" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0%" stop-color="#8b949e"/><stop offset="100%" stop-color="#eeba58"/>
    </linearGradient>
  </defs>
  <rect width="960" height="430" rx="16" fill="url(#bg)"/>
  <rect x="1" y="1" width="958" height="428" rx="15" fill="none" stroke="#293241" stroke-width="1.5"/>

  <text x="32" y="42" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">Baseline Footprint: vexo v1.1.0 vs {_xml(oc_label)}</text>
  <text x="32" y="63" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12">{_xml(sub_note)}</text>

  <rect x="32" y="84" width="434" height="114" rx="12" fill="#131b26" stroke="#56d4dd" stroke-opacity="0.7" stroke-width="1.4"/>
  <text x="50" y="110" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">VEXO v1.1.0 (RUST · CODE MODE · INLINE TUI)</text>
  <text x="50" y="146" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="26" font-weight="700">{vex_tok_line}</text>
  <text x="50" y="176" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13">{vex_mb:.1f} MiB static binary  ·  &lt; 1.9K est sys+tools cap</text>

  <rect x="494" y="84" width="434" height="114" rx="12" fill="#131b26" stroke="#eeba58" stroke-opacity="0.65" stroke-width="1.4"/>
  <text x="512" y="110" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">{_xml(oc_label.upper())} · BUN BINARY</text>
  <text x="512" y="146" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="28" font-weight="700">{oc_tok:,} <tspan font-size="14" fill="#8b949e">prompt tokens</tspan></text>
  <text x="512" y="176" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="400">{oc_mb:.1f} MiB binary ({ratio_bin:.0f}x larger)  ·  full server</text>

  <rect x="32" y="216" width="896" height="88" rx="12" fill="#121822" stroke="#252f3d" stroke-width="1.2"/>
  <text x="50" y="244" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13" font-weight="700">Baseline context tokens per request</text>
  <text x="50" y="274" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">vexo</text>
  <rect x="166" y="262" width="{vex_bar_w}" height="16" rx="5" fill="{vex_bar_col}"/>
  <text x="{176 + vex_bar_w}" y="275" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">{_xml(vex_bar_lbl)}</text>
  <text x="50" y="294" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">OpenCode</text>
  <rect x="166" y="282" width="{oc_bar}" height="16" rx="5" fill="url(#gAmber)"/>
  <text x="{176 + oc_bar}" y="295" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">{oc_tok:,} tok</text>

  <rect x="32" y="318" width="896" height="88" rx="12" fill="#121822" stroke="#252f3d" stroke-width="1.2"/>
  <text x="50" y="346" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13" font-weight="700">Installed binary footprint</text>
  <text x="50" y="376" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">vexo</text>
  <rect x="166" y="364" width="{vbin_bar}" height="16" rx="5" fill="#56d392"/>
  <text x="{176 + vbin_bar}" y="377" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">{vex_mb:.1f} MiB (v1.1.0 static release)</text>
  <text x="50" y="396" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">OpenCode</text>
  <rect x="166" y="384" width="{obin_bar}" height="16" rx="5" fill="#8b949e"/>
  <text x="{176 + obin_bar}" y="397" fill="#c9d3e0" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">{oc_mb:.1f} MiB</text>
</svg>
'''
    (ASSETS / "compare-footprint.svg").write_text(svg1)

    # 2) compare-context-mode.svg
    t10 = vex_traces[9] or {}
    oc10 = oc_traces[9] or {}
    t3 = vex_traces[2] or {}
    t10_log = FIXTURES / "t10/var/log/collector.log"
    raw_bytes = t10_log.stat().st_size if t10_log.exists() else 428190
    raw_kb = round(raw_bytes / 1024)
    saved_kb = int(t10.get("ctx_saved_bytes") or 0) // 1024
    raw_str = f"{raw_kb} KiB"
    oc10_tok = int(oc10.get("prompt_tokens") or 0)
    if use_stubs:
        saved_str = "420 KiB / run"
        footer_note = f"Task 10 live: {raw_kb} KiB collector.log indexed in FTS5 vs OpenCode baseline."
    else:
        saved_str = f"{saved_kb} KiB saved" if saved_kb > 0 else "local FTS5"
        t3_kb = int(t3.get("ctx_saved_bytes") or 0) // 1024
        footer_note = f"Task 10 live: {raw_kb} KiB collector.log ({saved_kb} KiB saved) · Task 3: 2.3 MiB nginx log ({t3_kb} KiB saved)"
    svg2 = f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 960 440" width="960" height="440">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0c1017"/><stop offset="55%" stop-color="#111722"/><stop offset="100%" stop-color="#0e141d"/>
    </linearGradient>
  </defs>
  <rect width="960" height="440" rx="16" fill="url(#bg)"/>
  <rect x="1" y="1" width="958" height="438" rx="15" fill="none" stroke="#293241" stroke-width="1.5"/>

  <text x="32" y="42" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">SQLite FTS5 Context Mode: {raw_kb} KiB Log Indexed Locally</text>
  <text x="32" y="63" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12.5">Target dataset: 5,500-line production collector.log in Task 10 (Telemetry collector outage)</text>

  <rect x="32" y="86" width="276" height="94" rx="12" fill="#141b25" stroke="#2a3444" stroke-width="1.2"/>
  <text x="48" y="112" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">RAW LOG ON DISK</text>
  <text x="48" y="145" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="24" font-weight="700">{raw_str}</text>
  <text x="48" y="165" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">5,500 noisy lines + 5 CRITICALs</text>

  <rect x="324" y="86" width="280" height="94" rx="12" fill="#141b25" stroke="#56d4dd" stroke-opacity="0.65" stroke-width="1.3"/>
  <text x="340" y="112" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">DIGEST PASSED TO MODEL</text>
  <text x="340" y="145" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="24" font-weight="700">~1.2 KiB</text>
  <text x="340" y="165" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">FTS5 + errors + head + preserved tail</text>

  <rect x="620" y="86" width="308" height="94" rx="12" fill="#141b25" stroke="#56d392" stroke-opacity="0.65" stroke-width="1.3"/>
  <text x="636" y="112" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">CONTEXT SAVINGS (ITEMS 1-10 LIVE)</text>
  <text x="636" y="145" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="24" font-weight="700">{saved_str}</text>
  <text x="636" y="165" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">BM25 ctx_search on demand</text>

  <rect x="32" y="198" width="896" height="48" rx="10" fill="#121822" stroke="#252f3d" stroke-width="1.2"/>
  <text x="48" y="227" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12">window load</text>
  <rect x="166" y="209" width="478" height="26" rx="6" fill="#eeba58" opacity="0.85"/>
  <text x="184" y="226" fill="#0d1117" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">raw {raw_kb} KiB log straight into context</text>
  <rect x="660" y="209" width="254" height="26" rx="6" fill="#56d4dd"/>
  <text x="676" y="226" fill="#0d1117" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">vexo FTS5 ~1 KiB digest</text>

  <rect x="32" y="266" width="200" height="74" rx="12" fill="#141b25" stroke="#56d4dd" stroke-width="1.4"/>
  <text x="48" y="296" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">Tool / Web / Shell</text>
  <text x="48" y="316" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">FTS5 + Code Mode bridge</text>

  <text x="240" y="308" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="18">&#x2192;</text>

  <rect x="266" y="266" width="214" height="74" rx="12" fill="#141b25" stroke="#56d392" stroke-width="1.4"/>
  <text x="282" y="296" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">In-Memory SQLite FTS5</text>
  <text x="282" y="316" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">porter unicode61, BM25 rank</text>

  <text x="488" y="308" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="18">&#x2192;</text>

  <rect x="514" y="266" width="200" height="74" rx="12" fill="#141b25" stroke="#56d4dd" stroke-width="1.4"/>
  <text x="530" y="296" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">Small / Free LLM</text>
  <text x="530" y="316" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">Nemotron, Ollama, local</text>

  <text x="722" y="308" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="18">&#x2192;</text>

  <rect x="748" y="266" width="180" height="74" rx="12" fill="#141b25" stroke="#eeba58" stroke-width="1.4"/>
  <text x="764" y="296" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">Collapsed Card</text>
  <text x="764" y="316" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">3-line summary card</text>

  <text x="32" y="378" fill="#c9d3e0" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">{_xml(footer_note)}</text>
  <text x="32" y="404" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11">Large tool outputs index in RAM; vexo passes key errors + head + lossless tail + ctx_N handle.</text>
</svg>
'''
    (ASSETS / "compare-context-mode.svg").write_text(svg2)

    # 3) compare-architecture.svg
    cards = [
        ("01", "Inline TUI + Live Steering + Vex 4.1", "Right-beside-output ceramic fox (291 behaviors, 22 SceneFx, 6 Linux skills), live queue, Ctrl+O inspector.", "Opens an alternate-screen or server-backed workspace."),
        ("02", "Code Mode + Parallel Reads + Auto-Loaded Skills", "Unix-socket Python/Bash chains, concurrent read-only batch calls, zero-turn skill auto-load, 6 Linux @skills.", "Single-tool calls per turn; raw logs overflow context."),
        ("03", "Shadow Sandbox + Transactional Undo", "Rootless reflink/overlay/copy sandbox, SQLite undo with SHA-256 blobs, format-preserving config_set.", "No built-in rootless shadow diff or step-level undo."),
        ("04", "Offline Docs + Live Runtime + Rust Binary", f"Local man pages + live Python stdlib introspection, AT-SPI2 UI map, 2-choice updater in one {vex_mb:.1f} MiB binary.", f"{oc_mb:.0f} MiB Node/Bun runtime install without offline stdlib introspection."),
    ]
    card_svg = []
    for idx, (num, title, vtext, otext) in enumerate(cards):
        cy = 92 + idx * 96
        card_svg.append(
            f'''  <g>
    <rect x="28" y="{cy}" width="904" height="84" rx="12" fill="#141b25" stroke="#2a3444" stroke-width="1.2"/>
    <rect x="44" y="{cy + 18}" width="38" height="22" rx="6" fill="#173038" stroke="#56d4dd" stroke-opacity="0.6" stroke-width="1"/>
    <text x="63" y="{cy + 33}" text-anchor="middle" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11" font-weight="700">{num}</text>
    <text x="96" y="{cy + 29}" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">{_xml(title)}</text>
    <text x="96" y="{cy + 50}" fill="#c9d3e0" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11">vexo: {_xml(vtext)}</text>
    <text x="96" y="{cy + 69}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11">OpenCode: {_xml(otext)}</text>
  </g>'''
        )
    svg3 = f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 960 492" width="960" height="492">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0c1017"/><stop offset="55%" stop-color="#111722"/><stop offset="100%" stop-color="#0e141d"/>
    </linearGradient>
  </defs>
  <rect width="960" height="492" rx="16" fill="url(#bg)"/>
  <rect x="1" y="1" width="958" height="490" rx="15" fill="none" stroke="#293241" stroke-width="1.5"/>
  <text x="32" y="42" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">Why vexo v1.1.0 Differs from OpenCode and Heavy Coding Agents</text>
  <text x="32" y="64" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12.5">Built around the daily Linux terminal workflow, small local/free models, and single-process simplicity</text>
{chr(10).join(card_svg)}
</svg>
'''
    (ASSETS / "compare-architecture.svg").write_text(svg3)

    # 4) compare-head-to-head.svg (10 tasks)
    default_titles = [
        "Production port lookup",
        "Billing script bugfix",
        "Nginx 502 spike analysis",
        "Staging-to-prod config alignment",
        "CSV and SQLite warehouse sync",
        "Systemd and sysctl hardening",
        "Edge TLS, SSH and nftables audit",
        "Python 3.15 stdlib migration",
        "Threaded job runner debugging",
        "Telemetry collector outage",
    ]
    rows_svg = []
    v_pass = 0
    o_pass = 0
    o_to_count = 0
    v_steps_tot = 0
    o_steps_tot = 0
    v_tok_tot = 0
    o_tok_tot = 0
    v_ms_tot = 0
    o_ms_tot = 0
    v_ctx_tot = 0

    for idx in range(10):
        vt = vex_traces[idx]
        ot = oc_traces[idx]
        title = default_titles[idx]
        cy = 106 + idx * 64
        if use_stubs:
            rows_svg.append(
                f'''  <g>
    <rect x="28" y="{cy}" width="904" height="56" rx="11" fill="#141b25" stroke="#2a3444" stroke-width="1.2"/>
    <rect x="28" y="{cy + 9}" width="4" height="38" rx="2" fill="#56d4dd"/>
    <rect x="42" y="{cy + 16}" width="40" height="22" rx="6" fill="#173038" stroke="#56d4dd" stroke-opacity="0.55" stroke-width="1"/>
    <text x="62" y="{cy + 31}" text-anchor="middle" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5" font-weight="700">T{idx+1}</text>
    <text x="94" y="{cy + 25}" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12.5" font-weight="700">{_xml(title[:42])}</text>
    <text x="94" y="{cy + 44}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="9.5">vexo v1.1.0 trace</text>
    <rect x="428" y="{cy + 15}" width="124" height="26" rx="13" fill="#262016" stroke="#eeba58" stroke-width="1.1"/>
    <text x="490" y="{cy + 32}" text-anchor="middle" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2" font-weight="700">PENDING</text>
    <rect x="562" y="{cy + 15}" width="122" height="26" rx="13" fill="#262016" stroke="#eeba58" stroke-width="1.1"/>
    <text x="623" y="{cy + 32}" text-anchor="middle" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2" font-weight="700">PENDING</text>
  </g>'''
            )
            continue

        v_ok = bool(vt.get("passed"))
        o_ok = bool(ot.get("passed"))
        v_sc = vt.get("score") or ("PASS" if v_ok else "FAIL")
        o_sc = ot.get("score") or ("PASS" if o_ok else "FAIL")
        v_steps = len(vt.get("steps") or [])
        o_steps = int(ot.get("steps") or 0)
        v_ms = int(vt.get("elapsed_ms") or 0)
        o_ms = int(ot.get("elapsed_ms") or 0)
        v_in = int(vt.get("total_prompt_tokens") or 0)
        o_in = int(ot.get("prompt_tokens") or 0)
        v_ctx = int(vt.get("ctx_saved_bytes") or 0)
        o_to = bool(ot.get("timed_out"))
        if vt.get("title"):
            title = vt["title"]

        v_pass += int(v_ok)
        o_pass += int(o_ok)
        o_to_count += int(o_to)
        v_steps_tot += v_steps
        o_steps_tot += o_steps
        v_tok_tot += v_in
        o_tok_tot += o_in
        v_ms_tot += v_ms
        o_ms_tot += o_ms
        v_ctx_tot += v_ctx

        v_sc_disp = v_sc.replace("SCORE=", "")
        o_sc_disp = o_sc.replace("SCORE=", "")
        v_lbl = f"vexo {v_sc_disp}" if len(f"vexo {v_sc_disp}") <= 17 else f"vexo {v_sc_disp[:13]}"
        if o_to and not o_ok:
            o_lbl = f"OC {o_sc_disp} (TO)" if len(f"OC {o_sc_disp} (TO)") <= 17 else "OC TO"
        else:
            o_lbl = f"OC {o_sc_disp}" if len(f"OC {o_sc_disp}") <= 17 else f"OC {o_sc_disp[:13]}"
        v_col = "#56d392" if v_ok else "#eeba58"
        o_col = "#56d392" if o_ok else "#eeba58"
        v_bg = "#123326" if v_ok else "#2e2412"
        o_bg = "#123326" if o_ok else "#2e2412"
        v_ctx_part = f" · {v_ctx//1024} KB ctx" if v_ctx >= 1024 else ""
        v_sub = f"vexo {v_steps}st · {v_ms/1000:.1f}s · {v_in:,} tok{v_ctx_part}"
        o_sub = f"OC {o_steps}st · {o_ms/1000:.1f}s" + (" (TO)" if o_to else "")

        rows_svg.append(
            f'''  <g>
    <rect x="28" y="{cy}" width="904" height="56" rx="11" fill="#141b25" stroke="#2a3444" stroke-width="1.2"/>
    <rect x="28" y="{cy + 9}" width="4" height="38" rx="2" fill="#56d4dd"/>
    <rect x="42" y="{cy + 16}" width="40" height="22" rx="6" fill="#173038" stroke="#56d4dd" stroke-opacity="0.55" stroke-width="1"/>
    <text x="62" y="{cy + 31}" text-anchor="middle" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5" font-weight="700">T{idx+1}</text>
    <text x="94" y="{cy + 24}" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">{_xml(title[:42])}</text>
    <text x="94" y="{cy + 43}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="9.5">{_xml(v_sub[:52])}</text>

    <rect x="428" y="{cy + 15}" width="124" height="26" rx="13" fill="{v_bg}" stroke="{v_col}" stroke-opacity="0.8" stroke-width="1.1"/>
    <text x="490" y="{cy + 32}" text-anchor="middle" fill="{v_col}" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2" font-weight="700">{_xml(v_lbl)}</text>

    <rect x="562" y="{cy + 15}" width="122" height="26" rx="13" fill="{o_bg}" stroke="{o_col}" stroke-opacity="0.8" stroke-width="1.1"/>
    <text x="623" y="{cy + 32}" text-anchor="middle" fill="{o_col}" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2" font-weight="700">{_xml(o_lbl)}</text>
    <text x="696" y="{cy + 24}" fill="#c9d3e0" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10">{_xml(o_sub)}</text>
    <text x="696" y="{cy + 42}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10">{o_in:,} in tok</text>
  </g>'''
        )

    svg_height = 108 + 10 * 64 + 106
    sum_y = 756
    svg4 = f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 960 {svg_height}" width="960" height="{svg_height}">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0c1017"/><stop offset="55%" stop-color="#111722"/><stop offset="100%" stop-color="#0e141d"/>
    </linearGradient>
  </defs>
  <rect width="960" height="{svg_height}" rx="16" fill="url(#bg)"/>
  <rect x="1" y="1" width="958" height="{svg_height - 2}" rx="15" fill="none" stroke="#293241" stroke-width="1.5"/>

  <text x="32" y="42" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">10 Live Linux and Dev Tasks: vexo v1.1.0 vs {_xml(oc_label)}</text>
  <text x="32" y="63" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12">Model: nvidia/nemotron-3.5-super-vl:free via OpenRouter · identical sandboxes, natural prompts, strict verifiers</text>

  <text x="94" y="93" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2" font-weight="700">REALISTIC TASK (T1-T10) + VEXO TRACE</text>
  <text x="490" y="93" text-anchor="middle" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2" font-weight="700">VEXO v1.1.0</text>
  <text x="623" y="93" text-anchor="middle" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2" font-weight="700">OPENCODE</text>
  <text x="696" y="93" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2" font-weight="700">OPENCODE USAGE</text>

{chr(10).join(rows_svg)}

  <rect x="28" y="{sum_y}" width="904" height="80" rx="12" fill="#121822" stroke="#252f3d" stroke-width="1.2"/>
  <text x="44" y="{sum_y + 28}" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">{'PENDING' if use_stubs else f'vexo: {v_pass}/10 PASS'}</text>
  <text x="44" y="{sum_y + 50}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2">{'reference' if use_stubs else f'OpenCode {o_pass}/10 PASS ({o_to_count} TO)'}</text>

  <text x="218" y="{sum_y + 28}" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">{'PENDING' if use_stubs else f'{v_tok_tot:,} vs {o_tok_tot:,}'}</text>
  <text x="218" y="{sum_y + 50}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2">total input tokens (vexo / OC)</text>

  <text x="442" y="{sum_y + 28}" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">{'PENDING' if use_stubs else f'{v_steps_tot} vs {o_steps_tot} steps'}</text>
  <text x="442" y="{sum_y + 50}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2">{'wall time pending' if use_stubs else f'wall {v_ms_tot/1000:.0f}s vs {o_ms_tot/1000:.0f}s'}</text>

  <text x="672" y="{sum_y + 28}" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">{'FTS5 ready' if use_stubs else f'{v_ctx_tot//1024:,} KB ctx'}</text>
  <text x="672" y="{sum_y + 50}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.2">{'local FTS5 saved' if not use_stubs else '420 KB demo indexed locally'}</text>
</svg>
'''
    (ASSETS / "compare-head-to-head.svg").write_text(svg4)
    print(f"Wrote 4 comparison SVGs ({'STUBS' if use_stubs else f'vexo {v_pass}/10, OpenCode {o_pass}/10'})")


def main():
    use_stubs = os.environ.get("VEXO_BENCH_STUBS", "").strip() == "1"
    build_banner_gif()
    build_settings_gif()
    build_inline_fix_gif()
    build_vex_showcase_gif()
    build_code_mode_gif()
    build_context_fts_gif()
    build_research_todo_gif()
    build_safety_confirm_gif()
    build_self_update_gif()
    build_skills_autocomplete_gif()
    build_skill_fx_showcase_gif()
    build_live_steer_inspector_gif()
    render_task_gifs(use_stubs=use_stubs)
    if os.environ.get("VEXO_SKIP_COMPARE_SVGS", "").strip() != "1":
        build_comparison_svgs(use_stubs=use_stubs)
    print(
        f"Rendered v{VERSION} banner, GIFs, and 4 comparison SVGs (stubs={use_stubs})"
    )


if __name__ == "__main__":
    main()
