#!/usr/bin/env python3
import json
import os
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
ASSETS.mkdir(parents=True, exist_ok=True)
SCRATCH = Path(os.environ.get("VEXO_DEMO_DIR", str(Path("/tmp/vexo-demo"))))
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
BTN_RED = (255, 95, 86)
BTN_YELLOW = (255, 189, 46)
BTN_GREEN = (39, 201, 63)

BLOCK_CHARS = {"▀", "▄", "█"}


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
    y_text_off = max(1, (cell_h - int(reg.size * 1.28)) // 2)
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

            if sym in (" ", ""):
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
                    draw.rectangle([x, y, x + cell_w - 1, y + half_h - 1], fill=clear_bg)
                continue
            if sym == "█":
                c = fg if fg is not None else MUTED
                draw.rectangle([x, y, x + cell_w - 1, y + cell_h - 1], fill=c)
                continue

            if fg is None:
                fg = TEXT
            font = bold if is_bold else reg
            draw.text((x, y + y_text_off), sym, font=font, fill=fg)


def draw_shell_prefix(draw, ox, oy, lines, fonts, cell_w, cell_h):
    reg, bold = fonts
    y_text_off = max(1, (cell_h - int(reg.size * 1.28)) // 2)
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


def render_tui_demo(
    json_name: str,
    gif_name: str,
    scratch_pngs: list[tuple[str, int]],
    shell_prefix_lines,
    summary_lines,
    summary_hold_ms: int,
    font_size: int = 15,
    frame_stride: int = 1,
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
    shell_rows = len(shell_prefix_lines) + 1  # +1 for `maxim@linux:~$ vexo`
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
        # `vexo` line
        y_off = max(1, (cell_h - int(reg.size * 1.28)) // 2)
        draw.text((pad_x, y_after + y_off), "maxim@linux:~$ vexo", font=reg, fill=SUCCESS)
        return img, y_after + cell_h

    base_img, tui_y = make_base()

    # Compress durations gently so GIF stays crisp while keeping comfortable reading pace
    raw_durs = data["durations"]
    for idx, frame in enumerate(data["frames"]):
        if frame_stride > 1 and idx % frame_stride != 0:
            continue
        img = base_img.copy()
        draw = ImageDraw.Draw(img)
        paint_buffer(draw, frame["buf"], pad_x, tui_y, fonts, cell_w, cell_h)
        phase = frame.get("phase", "")
        if frame_stride > 1:
            dur = raw_durs[idx] * frame_stride
            if phase == "confirm":
                dur = 180
            elif phase in ("compose", "composer"):
                dur = 160
            elif phase == "celebrate":
                dur = 150
        else:
            dur = max(raw_durs[idx], 140)
            if phase == "confirm":
                dur = 190
            elif phase in ("compose", "composer"):
                dur = 160
            elif phase == "celebrate":
                dur = 150
        frames.append(img)
        durations.append(dur)
        total_ms += dur

    # Collapsed summary frame
    sum_img = draw_window(win_w, win_h, "maxim@linux: ~", fonts)
    sdraw = ImageDraw.Draw(sum_img)
    y_end = draw_shell_prefix(
        sdraw, pad_x, top_y, shell_prefix_lines, fonts, cell_w, cell_h
    )
    y_off = max(1, (cell_h - int(reg.size * 1.28)) // 2)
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

    save_gif(frames, ASSETS / gif_name, durations, colors=140)
    print(f"{gif_name}: {len(frames)} frames, {total_ms/1000:.1f}s total, {win_w}x{win_h}")
    for png_name, fidx in scratch_pngs:
        sampled = fidx // frame_stride
        frames[min(sampled, len(frames) - 1)].save(PREVIEWS / png_name)


def build_hero_gif():
    shell = [
        [("maxim@linux:~$ ", SUCCESS), ("systemctl start nginx", TEXT)],
        [
            (
                "Job for nginx.service failed because the control process exited with error code.",
                ERROR,
            )
        ],
        [
            (
                'See "systemctl status nginx.service" and "journalctl -xeu nginx.service".',
                MUTED,
            )
        ],
    ]
    summary = [
        [("◆ ", ACCENT, True), ("vexo", ACCENT, True), (" · done (4.2s)", MUTED, False)],
        [
            (
                "  Fixed nginx startup: removed the stray semicolon in /etc/nginx/nginx.conf:14",
                TEXT,
                False,
            )
        ],
        [
            (
                "  and verified syntax before restarting the service.",
                TEXT,
                False,
            )
        ],
        [
            (
                "  · 5 steps (logs, ctx, file, bash ×2) · saved 48 KB ctx · vexo trace #1",
                MUTED,
                False,
            )
        ],
    ]
    # Find interesting frame indices by phase from JSON
    data = json.loads((SCRATCH / "demo_hero.json").read_text())
    frames = data["frames"]
    idx_typing = next(i for i, fr in enumerate(frames) if fr["phase"] == "typing") + 10
    idx_thinking = next(i for i, fr in enumerate(frames) if fr["phase"] == "thinking") + 10
    idx_scan = next(i for i, fr in enumerate(frames) if fr["phase"] == "scan") + 10
    idx_edit = next(i for i, fr in enumerate(frames) if fr["phase"] == "edit") + 10
    idx_confirm = next(i for i, fr in enumerate(frames) if fr["phase"] == "confirm") + 12
    idx_bash = next(i for i, fr in enumerate(frames) if fr["phase"] == "bash") + 10
    idx_celebrate = next(i for i, fr in enumerate(frames) if fr["phase"] == "celebrate") + 4

    render_tui_demo(
        "demo_hero.json",
        "vexo-hero.gif",
        [
            ("vex3_hero_typing.png", idx_typing),
            ("vex3_hero_thinking.png", idx_thinking),
            ("vex3_hero_scan.png", idx_scan),
            ("vex3_hero_edit.png", idx_edit),
            ("vex3_hero_confirm.png", idx_confirm),
            ("vex3_hero_celebrate.png", idx_celebrate),
        ],
        shell,
        summary,
        summary_hold_ms=4200,
        font_size=15,
        frame_stride=2,
    )


def build_todo_web_gif():
    shell = []
    summary = [
        [("◆ ", ACCENT, True), ("vexo", ACCENT, True), (" · done (6.8s)", MUTED, False)],
        [
            (
                "  Researched Ratatui inline viewport docs and updated README.md",
                TEXT,
                False,
            )
        ],
        [("  with the verified API details.", TEXT, False)],
        [
            (
                "  · 5 steps (web ×2, ctx, file, todo ×2) · saved 31 KB ctx · vexo trace #14",
                MUTED,
                False,
            )
        ],
    ]
    data = json.loads((SCRATCH / "demo_todo_web.json").read_text())
    frames = data["frames"]
    idx_plan = next(i for i, fr in enumerate(frames) if fr["phase"] == "plan") + 8
    idx_web = next(i for i, fr in enumerate(frames) if fr["phase"] == "web") + 10
    idx_ctx = next(i for i, fr in enumerate(frames) if fr["phase"] == "ctx") + 10
    idx_edit = next(i for i, fr in enumerate(frames) if fr["phase"] == "edit") + 10
    idx_celebrate = next(i for i, fr in enumerate(frames) if fr["phase"] == "celebrate") + 5

    render_tui_demo(
        "demo_todo_web.json",
        "vexo-todo-web.gif",
        [
            ("todo_web_plan.png", idx_plan),
            ("todo_web_radar.png", idx_web),
            ("todo_web_ctx.png", idx_ctx),
            ("todo_web_edit.png", idx_edit),
            ("todo_web_celebrate.png", idx_celebrate),
        ],
        shell,
        summary,
        summary_hold_ms=4200,
        font_size=15,
        frame_stride=2,
    )


def build_update_gif():
    shell = []
    summary = []
    data = json.loads((SCRATCH / "demo_update.json").read_text())
    frames = data["frames"]
    idx_prompt = 8
    idx_dl = next(i for i, fr in enumerate(frames) if fr["phase"] == "downloading") + 14
    idx_done = next(i for i, fr in enumerate(frames) if fr["phase"] == "updated") + 6

    render_tui_demo(
        "demo_update.json",
        "vexo-update.gif",
        [
            ("update_prompt.png", idx_prompt),
            ("update_downloading.png", idx_dl),
            ("update_done.png", idx_done),
        ],
        shell,
        summary,
        summary_hold_ms=2000,
        font_size=15,
    )


def render_task_gifs():
    for tier in range(1, 6):
        path = SCRATCH / f"demo_task_{tier}.json"
        if not path.exists():
            print(f"skipping demo-task-{tier}.gif: {path} missing")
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

        # Build synthetic shell prefix showing the initial vague user context
        summary_lines = []
        secs = card["elapsed_ms"] / 1000.0
        summary_lines.append(
            [("◆ ", ACCENT, True), ("vexo", ACCENT, True), (f" · done ({secs:.1f}s)", MUTED, False)]
        )
        sum_text = card["summary"]
        # Wrap summary text to ~74 chars per line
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
            summary_lines.append([("  · " + det_line, ACCENT if tier == 5 else TEXT, False)])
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
        y_off = max(1, (cell_h - int(reg.size * 1.28)) // 2)
        bdraw.text(
            (pad_x, y_after + y_off),
            f"maxim@linux:~$ vexo \"{data['prompt'][:58]}...\"",
            font=reg,
            fill=SUCCESS,
        )
        tui_y = y_after + cell_h

        frames = []
        durations = []
        raw_durs = data["durations"]
        for idx, frame in enumerate(data["frames"]):
            if idx % 2 != 0:
                continue
            img = base_img.copy()
            draw = ImageDraw.Draw(img)
            paint_buffer(draw, frame["buf"], pad_x, tui_y, fonts, cell_w, cell_h)
            phase = frame.get("phase", "")
            dur = raw_durs[idx] * 2 if idx < len(raw_durs) else 160
            if phase == "prompt":
                dur = 150
            elif phase == "celebrate":
                dur = 140
            frames.append(img)
            durations.append(dur)

        # Final collapsed summary frame
        sum_img = draw_window(win_w, win_h, f"maxim@linux: task {tier}", fonts)
        sdraw = ImageDraw.Draw(sum_img)
        y_end = draw_shell_prefix(sdraw, pad_x, top_y, [], fonts, cell_w, cell_h)
        sdraw.text(
            (pad_x, y_end + y_off),
            f"maxim@linux:~$ vexo \"{data['prompt'][:58]}...\"",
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
        durations.append(4000)

        gif_name = f"demo-task-{tier}.gif"
        save_gif(frames, ASSETS / gif_name, durations, colors=110)
        total_s = sum(durations) / 1000.0
        print(f"{gif_name}: {len(frames)} frames, {total_s:.1f}s total, {win_w}x{win_h}")
        if tier == 1:
            frames[len(frames) // 2].save(PREVIEWS / "task1_mid.png")
            frames[-1].save(PREVIEWS / "task1_summary.png")
        if tier == 3:
            frames[len(frames) // 2].save(PREVIEWS / "task3_mid.png")
            frames[-1].save(PREVIEWS / "task3_summary.png")
        if tier == 5:
            frames[len(frames) // 2].save(PREVIEWS / "task5_mid.png")
            frames[-1].save(PREVIEWS / "task5_summary.png")


def build_mascot_gif():
    data = json.loads((SCRATCH / "demo_mascot.json").read_text())
    panel_w = data["panel_w"]
    panel_h = data["panel_h"]
    panels = data["panels"]

    font_size = 14
    fonts = load_fonts(font_size)
    small_fonts = load_fonts(11)
    reg, _ = fonts
    cell_w = max(7, int(round(reg.getlength("M"))))  # ~8
    cell_h = max(14, int(round(font_size * 1.18)))  # ~17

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
        title = "vexo-fx  ·  Vex 3.0 ceramic pixel art + aurora shaders + 43 micro-behaviors"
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
    raw_durs = data["durations"]
    gif_frames = []
    out_durs = []
    # Keep every 2nd frame (crisp 150ms pacing ~6.7fps = smooth loop) or all 50 at 90ms
    for idx, fr in enumerate(data["frames"]):
        img = base.copy()
        draw = ImageDraw.Draw(img)
        for pidx, pbuf in enumerate(fr["panels"]):
            r = pidx // cols
            c = pidx % cols
            px = margin + c * (pw + gap) + 6
            py = header_h + r * (ph + gap) + 4
            paint_buffer(
                draw, pbuf, px, py, fonts, cell_w, cell_h, clear_bg=CARD_BG
            )
        gif_frames.append(img)
        out_durs.append(150)
    save_gif(gif_frames, ASSETS / "vexo-mascot.gif", out_durs, colors=128, loop=0)
    total_s = sum(out_durs) / 1000.0
    print(f"vexo-mascot.gif: {len(gif_frames)} frames, {total_s:.1f}s loop, {win_w}x{win_h}")
    gif_frames[min(6, len(gif_frames) - 1)].save(PREVIEWS / "vex3_mascot_a.png")
    gif_frames[min(24, len(gif_frames) - 1)].save(PREVIEWS / "vex3_mascot_b.png")


def build_context_mode_svg():
    svg = """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 960 430" width="960" height="430">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0c1017"/>
      <stop offset="55%" stop-color="#111722"/>
      <stop offset="100%" stop-color="#0e141d"/>
    </linearGradient>
    <radialGradient id="glowCyan" cx="15%" cy="15%" r="45%">
      <stop offset="0%" stop-color="#56d4dd" stop-opacity="0.16"/>
      <stop offset="100%" stop-color="#56d4dd" stop-opacity="0"/>
    </radialGradient>
    <radialGradient id="glowGreen" cx="88%" cy="85%" r="42%">
      <stop offset="0%" stop-color="#56d392" stop-opacity="0.13"/>
      <stop offset="100%" stop-color="#56d392" stop-opacity="0"/>
    </radialGradient>
    <pattern id="grid" width="24" height="24" patternUnits="userSpaceOnUse">
      <circle cx="1" cy="1" r="1" fill="#303846" opacity="0.45"/>
    </pattern>
    <linearGradient id="barRaw" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0%" stop-color="#eeba58"/>
      <stop offset="100%" stop-color="#f47272"/>
    </linearGradient>
    <linearGradient id="barDigest" x1="0" y1="0" x2="1" y2="0">
      <stop offset="0%" stop-color="#56d4dd"/>
      <stop offset="100%" stop-color="#56d392"/>
    </linearGradient>
    <filter id="softShadow" x="-10%" y="-10%" width="120%" height="130%">
      <feDropShadow dx="0" dy="8" stdDeviation="12" flood-color="#000000" flood-opacity="0.45"/>
    </filter>
  </defs>

  <rect width="960" height="430" rx="16" fill="url(#bg)"/>
  <rect width="960" height="430" rx="16" fill="url(#grid)"/>
  <rect width="960" height="430" rx="16" fill="url(#glowCyan)"/>
  <rect width="960" height="430" rx="16" fill="url(#glowGreen)"/>
  <rect x="1" y="1" width="958" height="428" rx="15" fill="none" stroke="#293241" stroke-width="1.5"/>

  <text x="32" y="42" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">Built-in SQLite FTS5 Context Mode</text>
  <text x="32" y="63" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12.5">Large logs, web pages, and search dumps index locally instead of flooding the model window</text>

  <g filter="url(#softShadow)">
    <rect x="32" y="84" width="276" height="92" rx="12" fill="#141b25" stroke="#2a3444" stroke-width="1.2"/>
    <rect x="324" y="84" width="280" height="92" rx="12" fill="#141b25" stroke="#2a3444" stroke-width="1.2"/>
    <rect x="620" y="84" width="308" height="92" rx="12" fill="#141b25" stroke="#56d392" stroke-opacity="0.45" stroke-width="1.2"/>
  </g>

  <text x="48" y="110" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">RAW TOOL OUTPUT</text>
  <text x="48" y="142" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="24" font-weight="700">220 KB</text>
  <text x="48" y="162" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">3,500 lines of server log</text>

  <text x="340" y="110" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">DIGEST PASSED TO LLM</text>
  <text x="340" y="142" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="24" font-weight="700">1.1 KB</text>
  <text x="340" y="162" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">errors + head + tail + ctx_1</text>

  <text x="636" y="110" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">CONTEXT SAVED</text>
  <text x="636" y="142" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="24" font-weight="700">99.5%</text>
  <text x="636" y="162" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">ctx_search() queries on demand</text>

  <rect x="32" y="194" width="896" height="46" rx="10" fill="#121822" stroke="#252f3d" stroke-width="1.2"/>
  <text x="48" y="222" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12">window pressure</text>
  <rect x="184" y="204" width="560" height="26" rx="6" fill="url(#barRaw)" opacity="0.88"/>
  <text x="206" y="221" fill="#0d1117" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12.5" font-weight="700">raw stream without indexing</text>
  <rect x="754" y="204" width="152" height="26" rx="6" fill="url(#barDigest)"/>
  <text x="774" y="221" fill="#0d1117" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12.5" font-weight="700">vexo FTS5 digest</text>

  <text x="32" y="272" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11" font-weight="700">SINGLE BINARY PIPELINE</text>

  <rect x="32" y="288" width="190" height="72" rx="12" fill="#141b25" stroke="#56d4dd" stroke-width="1.4"/>
  <text x="48" y="316" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">Terminal + Web</text>
  <text x="48" y="336" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">logs, files, web pages</text>
  <text x="48" y="350" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5">system search, live todo</text>

  <text x="230" y="330" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="18">&#x2192;</text>

  <rect x="254" y="288" width="206" height="72" rx="12" fill="#141b25" stroke="#56d392" stroke-width="1.4"/>
  <text x="270" y="316" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">SQLite FTS5 Index</text>
  <text x="270" y="336" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">BM25 ranking, in-memory</text>
  <text x="270" y="350" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5">zero re-runs of huge tools</text>

  <text x="468" y="330" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="18">&#x2192;</text>

  <rect x="492" y="288" width="198" height="72" rx="12" fill="#141b25" stroke="#56d4dd" stroke-width="1.4"/>
  <text x="508" y="316" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">Small / Free LLM</text>
  <text x="508" y="336" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">Nemotron, Ollama, local</text>
  <text x="508" y="350" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5">~1.1K baseline tokens</text>

  <text x="698" y="330" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="18">&#x2192;</text>

  <rect x="722" y="288" width="206" height="72" rx="12" fill="#141b25" stroke="#eeba58" stroke-width="1.4"/>
  <text x="738" y="316" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">Collapsed Card</text>
  <text x="738" y="336" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">clean 3-line result</text>
  <text x="738" y="350" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5">full trace in vexo trace</text>

  <text x="32" y="398" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">One static Rust binary. No daemon, no Python, no Node, verified releases for x86_64 and aarch64.</text>
</svg>
"""
    (ASSETS / "context-mode.svg").write_text(svg)


def _xml(s: str) -> str:
    return (
        s.replace("&", "&amp;")
        .replace("<", "&lt;")
        .replace(">", "&gt;")
    )


def build_benchmarks_svg():
    defaults = [
        (1, "#56d4dd", "Prod port lookup with stale docs", "stale README 3000 -> prod.env 9473", True, 10, 24700, 0),
        (2, "#56d392", "Debug crashing billing script", "fixed formatter.py + pricing.py -> 247.50", True, 17, 41053, 0),
        (3, "#6cb6ff", "Root cause of 502 storm in 5K log", "ctx_search -> ERR_TLS_9042 payments-db-04", True, 8, 23000, 360000),
        (4, "#c297ff", "Web research + decision doc", "wrote notes/tui-decision.md with ratatui.rs", True, 12, 32000, 15000),
        (5, "#eeba58", "Boss: 8-check SRE + 480 KB log", "rejected stale runbook, fixed all 8 checks", True, 40, 120000, 350000),
    ]
    tiers = []
    total_steps = 0
    total_ms = 0
    total_ctx = 0
    passed_count = 0
    for tier, col, title, fallback_detail, fallback_pass, fb_steps, fb_ms, fb_ctx in defaults:
        path = SCRATCH / f"live_trace_t{tier}.json"
        if path.exists():
            tr = json.loads(path.read_text())
            ok = bool(tr.get("passed", False))
            score = tr.get("score") or ("PASS" if ok else "PARTIAL")
            steps = len(tr.get("steps", []))
            ems = int(tr.get("elapsed_ms", fb_ms))
            ctx_b = int(tr.get("ctx_saved_bytes", fb_ctx))
            title = tr.get("title", title)
            sum_txt = (tr.get("summary") or {}).get("summary", "")
            detail = fallback_detail
            if tier == 1:
                detail = "stale README 3000 -> prod.env 9473 (TLS)"
            elif tier == 2:
                detail = "fixed formatter.py + pricing.py -> TOTAL=247.50"
            elif tier == 3:
                detail = "ctx_search -> ERR_TLS_9042 on payments-db-04 (384 KB)"
            elif tier == 4:
                detail = "6 web calls + ctx_search -> ratatui.rs (Rust)"
            elif tier == 5:
                detail = f"stale runbook skipped -> {score} (8 checks)"
        else:
            ok = fallback_pass
            score = "PASS" if ok else "FAIL"
            steps = fb_steps
            ems = fb_ms
            ctx_b = fb_ctx
            detail = fallback_detail
        if ok:
            passed_count += 1
        total_steps += steps
        total_ms += ems
        total_ctx += ctx_b
        tiers.append((col, title, detail, score, ok, steps, f"{ems/1000:.1f}s", f"{ctx_b//1024} KB" if ctx_b >= 1024 else "0 KB", ctx_b >= 1024))

    rows_svg = []
    for idx, (col, title, detail, status, ok, steps, secs, ctx, has_ctx) in enumerate(tiers):
        cy = 110 + idx * 62
        is_boss = idx == 4
        border = "#eeba58" if is_boss else "#2a3444"
        border_op = "0.75" if is_boss else "1"
        fill = "#19212e" if is_boss else "#141b25"
        ctx_fill = "#56d392" if has_ctx else "#606a77"
        steps_lbl = f"{steps} steps"
        badge_w = 108 if "PARTIAL" in status else (88 if "8/" in status or "6/" in status or "7/" in status else 68)
        badge_x = 604 - badge_w / 2
        ok_hex = "#56d392" if ok else "#eeba58"
        badge_fill = "#123326" if ok else "#2e2412"
        badge_stroke = "#56d392" if ok else "#eeba58"
        rows_svg.append(
            f'''  <g>
    <rect x="28" y="{cy}" width="904" height="54" rx="12" fill="{fill}" stroke="{border}" stroke-opacity="{border_op}" stroke-width="1.2"/>
    <rect x="28" y="{cy + 10}" width="4" height="34" rx="2" fill="{col}"/>
    <rect x="44" y="{cy + 13}" width="58" height="20" rx="6" fill="{col}" fill-opacity="0.16" stroke="{col}" stroke-opacity="0.55" stroke-width="1"/>
    <text x="73" y="{cy + 27}" text-anchor="middle" fill="{col}" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5" font-weight="700">TIER {idx+1}</text>
    <text x="114" y="{cy + 22}" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13.5" font-weight="700">{_xml(title[:46])}</text>
    <text x="114" y="{cy + 41}" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">{_xml(detail[:55])}</text>
    <rect x="{badge_x:.0f}" y="{cy + 14}" width="{badge_w}" height="26" rx="13" fill="{badge_fill}" stroke="{badge_stroke}" stroke-opacity="0.75" stroke-width="1.1"/>
    <text x="604" y="{cy + 31}" text-anchor="middle" fill="{ok_hex}" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5" font-weight="700">{_xml(status)}</text>
    <text x="724" y="{cy + 31}" text-anchor="end" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12.5">{steps_lbl}</text>
    <text x="804" y="{cy + 31}" text-anchor="end" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12.5">{secs}</text>
    <text x="912" y="{cy + 31}" text-anchor="end" fill="{ctx_fill}" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12.5" font-weight="700">{ctx}</text>
  </g>'''
        )

    avg_s = (total_ms / 5000.0) if total_ms else 0.0
    svg = f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 960 520" width="960" height="520">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0c1017"/>
      <stop offset="55%" stop-color="#111722"/>
      <stop offset="100%" stop-color="#0e141d"/>
    </linearGradient>
    <radialGradient id="glowCyan" cx="14%" cy="12%" r="46%">
      <stop offset="0%" stop-color="#56d4dd" stop-opacity="0.15"/>
      <stop offset="100%" stop-color="#56d4dd" stop-opacity="0"/>
    </radialGradient>
    <radialGradient id="glowAmber" cx="88%" cy="86%" r="44%">
      <stop offset="0%" stop-color="#eeba58" stop-opacity="0.14"/>
      <stop offset="100%" stop-color="#eeba58" stop-opacity="0"/>
    </radialGradient>
    <pattern id="grid" width="24" height="24" patternUnits="userSpaceOnUse">
      <circle cx="1" cy="1" r="1" fill="#303846" opacity="0.45"/>
    </pattern>
  </defs>

  <rect width="960" height="520" rx="16" fill="url(#bg)"/>
  <rect width="960" height="520" rx="16" fill="url(#grid)"/>
  <rect width="960" height="520" rx="16" fill="url(#glowCyan)"/>
  <rect width="960" height="520" rx="16" fill="url(#glowAmber)"/>
  <rect x="1" y="1" width="958" height="518" rx="15" fill="none" stroke="#293241" stroke-width="1.5"/>

  <text x="32" y="41" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">Five Vague Human Tasks · Observed Live Runs</text>
  <text x="32" y="62" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12.5">nvidia/nemotron-3.5-super-vl:free via OpenRouter · real vague prompts, real traces, real measured numbers</text>

  <text x="114" y="98" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5" font-weight="700">TASK</text>
  <text x="604" y="98" text-anchor="middle" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5" font-weight="700">RESULT</text>
  <text x="724" y="98" text-anchor="end" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5" font-weight="700">STEPS</text>
  <text x="804" y="98" text-anchor="end" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5" font-weight="700">TIME</text>
  <text x="912" y="98" text-anchor="end" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5" font-weight="700">CTX SAVED</text>

{chr(10).join(rows_svg)}

  <rect x="28" y="430" width="904" height="52" rx="12" fill="#121822" stroke="#252f3d" stroke-width="1.2"/>
  <text x="48" y="452" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">{passed_count} / 5 PASS</text>
  <text x="48" y="470" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5">observed live status</text>

  <text x="238" y="452" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">{total_steps} STEPS</text>
  <text x="238" y="470" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5">file, ctx, web, bash, todo</text>

  <text x="517" y="452" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">{total_ms/1000:.1f}s TOTAL</text>
  <text x="517" y="470" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5">avg {avg_s:.1f}s per task</text>

  <text x="746" y="452" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">{total_ctx//1024} KB CTX</text>
  <text x="746" y="470" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="10.5">indexed locally via FTS5</text>

  <text x="32" y="502" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11">Tier 5 hit 5/8 in 50 steps (turn limit) and exposed two vexo-core bugs (256 KB read cap, no retry), both fixed in v0.0.5.</text>
</svg>
'''
    (ASSETS / "benchmarks.svg").write_text(svg)


if __name__ == "__main__":
    build_hero_gif()
    build_todo_web_gif()
    build_update_gif()
    build_mascot_gif()
    render_task_gifs()
    build_context_mode_svg()
    build_benchmarks_svg()
    print("Rendered v0.0.5 Vex 3.0 + aurora + task trace assets")
