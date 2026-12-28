#!/usr/bin/env python3
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
ASSETS.mkdir(parents=True, exist_ok=True)
SCRATCH = Path(
    "/home/maxim/.gemini/antigravity/brain/799d0248-0bf0-4ccc-ab79-b273ffd8fb9c/scratch"
)
SCRATCH.mkdir(parents=True, exist_ok=True)

FONT_REG = "/home/maxim/.local/share/fonts/jetbrains-mono-nerd/JetBrainsMonoNerdFont-Regular.ttf"
FONT_BOLD = "/home/maxim/.local/share/fonts/jetbrains-mono-nerd/JetBrainsMonoNerdFont-Bold.ttf"

BG = (13, 16, 22)
CARD_BG = (18, 23, 31)
CHROME_BG = (21, 26, 35)
BORDER = (45, 52, 64)
TEXT = (230, 237, 243)
MUTED = (139, 148, 158)
DIM = (96, 106, 119)
RAIL_DIM = (54, 72, 86)
ACCENT = (86, 212, 221)
SUCCESS = (86, 211, 146)
WARNING = (238, 186, 88)
ERROR = (242, 114, 114)
WEB_BADGE = (110, 188, 255)
FILE_BADGE = (186, 152, 255)
FIND_BADGE = (92, 224, 198)
MASCOT_BODY = (168, 206, 224)
MASCOT_DIM = (96, 112, 128)
BTN_RED = (255, 95, 86)
BTN_YELLOW = (255, 189, 46)
BTN_GREEN = (39, 201, 63)


def load_fonts(size: int):
    return (
        ImageFont.truetype(FONT_REG, size),
        ImageFont.truetype(FONT_BOLD, size),
    )


def draw_window(width: int, height: int, title: str, fonts) -> Image.Image:
    img = Image.new("RGB", (width, height), BG)
    draw = ImageDraw.Draw(img)
    reg, _ = fonts

    draw.rounded_rectangle(
        [1, 1, width - 2, height - 2], radius=12, fill=BG, outline=BORDER, width=2
    )

    bar_h = 38
    draw.rounded_rectangle([1, 1, width - 2, bar_h + 12], radius=12, fill=CHROME_BG)
    draw.rectangle([1, bar_h - 1, width - 2, bar_h + 1], fill=BORDER)

    for idx, color in enumerate([BTN_RED, BTN_YELLOW, BTN_GREEN]):
        cx = 22 + idx * 22
        cy = bar_h // 2
        draw.ellipse([cx - 6, cy - 6, cx + 6, cy + 6], fill=color)

    tw = draw.textlength(title, font=reg)
    draw.text(((width - tw) / 2, 10), title, font=reg, fill=MUTED)
    return img


def compose_base(
    lines, width: int, height: int, fonts, title="maxim@linux: ~", line_height=24
):
    img = draw_window(width, height, title, fonts)
    draw = ImageDraw.Draw(img)
    reg, bold = fonts
    y = 50
    for segments, _ in lines:
        x = 24
        for seg in segments:
            text, color = seg[0], seg[1]
            if len(seg) > 2 and isinstance(seg[2], bool):
                sf = bold if seg[2] else reg
            elif len(seg) > 2 and seg[2] is not None:
                sf = seg[2]
            else:
                sf = reg
            draw.text((x, y), text, font=sf, fill=color)
            x += draw.textlength(text, font=sf)
        y += line_height
    return img


# Exact glyph-faithful mascot renderer matching crates/vexo-tui/src/mascot.rs
def mascot_frame_data(mood: str, tick: int):
    if mood == "idle":
        blink_phase = tick % 42
        double_blink = 42 <= (tick % 168) <= 44
        if blink_phase <= 1 or double_blink:
            visor = "█ ─   ─ █"
        elif 14 <= (tick % 60) <= 21:
            visor = "█ ●  ●  █"
        elif 36 <= (tick % 60) <= 43:
            visor = "█  ●  ● █"
        else:
            visor = "█ ●   ● █"
        ears = "▄▀▄▄▄▄▄▀▄"
        if tick % 52 in (12, 13):
            ears = "▄▁▄▄▄▄▄▀▄"
        elif tick % 52 in (38, 39):
            ears = "▄▀▄▄▄▄▄▁▄"
        aura_l = "·" if 14 <= (tick % 60) <= 21 else ""
        aura_r = "·" if 36 <= (tick % 60) <= 43 else ""
        return (
            ears,
            visor,
            "▀▄  ─  ▄▀",
            ACCENT,
            MASCOT_BODY,
            MUTED,
            "ready",
            0,
            aura_l,
            aura_r,
        )
    if mood == "typing":
        chars = ["█●    ● █", "█ ●   ● █", "█  ●   ●█"]
        visor = chars[tick % len(chars)]
        ears = "▄▀▄▄▄▄▄▀▄" if tick % 2 == 0 else "▄█▄▄▄▄▄█▄"
        aura_l = ">" if tick % 2 == 0 else " "
        return (
            ears,
            visor,
            "▀▄  o  ▄▀",
            ACCENT,
            MASCOT_BODY,
            ACCENT,
            "typing",
            0,
            aura_l,
            "",
        )
    if mood == "awake":
        chin = "▀▄  o  ▄▀" if tick % 2 == 0 else "▀▄  ─  ▄▀"
        return (
            "▛▀▄▄▄▄▄▀▜",
            "█ ◉   ◉ █",
            chin,
            ACCENT,
            MASCOT_BODY,
            ACCENT,
            "awake",
            -1 if tick % 2 == 0 else 0,
            "",
            "!",
        )
    if mood == "sleepy":
        chin = "▀▄  ·  ▄▀" if tick % 2 == 0 else "▀▄  o  ▄▀"
        z_phase = tick % 3
        aura_r = ["z", "zZ", "zZz"][z_phase]
        return (
            "▁▄▄▄▄▄▄▄▁",
            "█ ─   ─ █",
            chin,
            MASCOT_DIM,
            MASCOT_DIM,
            MUTED,
            "dozing",
            0,
            "",
            aura_r,
        )
    if mood == "thinking":
        phase = tick % 4
        visors = ["█ ▘   ▘ █", "█ ●   ● █", "█ ▝   ▝ █", "█  ◉ ◉  █"]
        sparks = [("◇", "·"), ("·", "◇"), ("o", "·"), ("*", "o")]
        bob = -1 if ((tick // 2) % 2) == 0 else 0
        return (
            "▄▀▄▄▄▄▄▀▄",
            visors[phase],
            "▀▄  ~  ▄▀",
            ACCENT,
            MASCOT_BODY,
            ACCENT,
            "thinking",
            bob,
            sparks[phase][0],
            sparks[phase][1],
        )
    if mood == "web":
        visor = "█ ◎   ◎ █" if (tick // 2) % 2 == 0 else "█  ◎ ◎  █"
        wave = tick % 3
        r_arc = [")", "))", ")))"][wave]
        l_arc = ["", " (", "(("][wave]
        return (
            "▄▀▄▄▄▄▄▀▄",
            visor,
            "▀▄  o  ▄▀",
            WEB_BADGE,
            MASCOT_BODY,
            WEB_BADGE,
            "radar",
            0,
            l_arc,
            r_arc,
        )
    if mood == "find":
        visors = ["█ ◂ ──◂ █", "█ ▸─ ─◂ █", "█ ▸── ▸ █"]
        sparks = [("◇", "·"), ("·", "◇"), ("·", "◇")]
        p = tick % 3
        return (
            "▄▀▄▄▄▄▄▀▄",
            visors[p],
            "▀▄  ·  ▄▀",
            FIND_BADGE,
            MASCOT_BODY,
            FIND_BADGE,
            "scanning",
            0,
            sparks[p][0],
            sparks[p][1],
        )
    if mood == "bash":
        visor = "█ ▪   ▪ █" if tick % 4 == 0 else "█ ■   ■ █"
        cmd = [">_", ">", "_"][tick % 3]
        return (
            "▄▀▄▄▄▄▄▀▄",
            visor,
            "▀▄ ━━━ ▄▀",
            WARNING,
            MASCOT_BODY,
            WARNING,
            "running",
            0,
            "",
            cmd,
        )
    if mood == "editing":
        visor = "█ ●   ─ █" if (tick // 2) % 2 == 0 else "█ ─   ● █"
        sym = ["*", "+", "·"][tick % 3]
        return (
            "▄▀▄▄▄▄▄▀▄",
            visor,
            "▀▄  ·  ▄▀",
            FILE_BADGE,
            MASCOT_BODY,
            FILE_BADGE,
            "editing",
            0,
            "·",
            sym,
        )
    if mood == "planning":
        visor = "█ ▴   ▴ █" if tick % 2 == 0 else "█ ◉   ◉ █"
        return (
            "▛▀▄▄▄▄▄▀▜",
            visor,
            "▀▄ ╰─╯ ▄▀",
            SUCCESS,
            MASCOT_BODY,
            SUCCESS,
            "planning",
            -1 if tick % 2 == 0 else 0,
            "",
            "✓" if tick % 2 == 0 else "·",
        )
    if mood == "confirm":
        chin = "▀▄  o  ▄▀" if tick % 2 == 0 else "▀▄  ~  ▄▀"
        return (
            "▛▀▄▄▄▄▄▀▜",
            "█ ◉   ◉ █",
            chin,
            WARNING,
            MASCOT_BODY,
            WARNING,
            "confirm",
            0,
            "",
            "!" if tick % 2 == 0 else " ",
        )
    if mood == "updating":
        visor = "█ ▘   ▝ █" if (tick // 2) % 2 == 0 else "█ ◉   ◉ █"
        drops = ["↓", "↓", "·", " "]
        return (
            "▄▀▄▄▄▄▄▀▄",
            visor,
            "▀▄  ·  ▄▀",
            ACCENT,
            MASCOT_BODY,
            ACCENT,
            "updating",
            0,
            "",
            drops[tick % 4],
        )
    if mood == "celebrate":
        visor = "█ ▴   ▴ █" if tick % 2 == 0 else "█ ◉   ◉ █"
        ls = "*" if tick % 2 == 0 else "·"
        rs = ["+", "*", "·", "*"][tick % 4]
        return (
            "▛▀▄▄▄▄▄▀▜",
            visor,
            "▀▄ ╰─╯ ▄▀",
            SUCCESS,
            MASCOT_BODY,
            SUCCESS,
            "done!",
            -1 if tick % 2 == 0 else 0,
            ls,
            rs,
        )
    # error
    return (
        "▁▄▄▄▄▄▄▄▁",
        "█ ×   × █",
        "▀▄ ╭─╮ ▄▀",
        ERROR,
        MASCOT_BODY,
        ERROR,
        "oops",
        0,
        "",
        "×",
    )


def draw_mascot_stage(
    draw: ImageDraw.ImageDraw,
    origin_x: int,
    origin_y: int,
    mood: str,
    tick: int,
    fonts,
    col_w: int = 12,
    row_h: int = 19,
    show_caption: bool = True,
):
    _reg, bold = fonts
    ears, visor, chin, eye_color, body_color, mood_color, caption, bob, aura_l, aura_r = (
        mascot_frame_data(mood, tick)
    )
    del col_w, row_h

    cell_w = max(1, int(round(draw.textlength("█", font=bold))))
    cell_h = max(12, int(round(bold.size * 1.16)))
    stage_w = 18 * cell_w
    base_x = origin_x + (stage_w - 9 * cell_w) // 2
    base_y = origin_y + (1 + bob) * cell_h

    def draw_cells(x: int, y: int, text: str, colors):
        for i, ch in enumerate(text):
            draw.text((x + i * cell_w, y), ch, font=bold, fill=colors[i])

    if aura_l:
        lx = base_x - len(aura_l) * cell_w
        ly = base_y + cell_h
        draw_cells(lx, ly, aura_l, [mood_color] * len(aura_l))
    if aura_r:
        rx = base_x + 10 * cell_w
        if mood == "sleepy":
            ly = base_y + 2
        elif mood in ("planning", "celebrate", "editing", "awake"):
            ly = base_y
        else:
            ly = base_y + cell_h
        draw_cells(rx, ly, aura_r, [mood_color] * len(aura_r))

    draw_cells(base_x, base_y, ears, [body_color] * len(ears))

    vy = base_y + cell_h
    v_colors = [
        body_color if (i == 0 or i == len(visor) - 1) else eye_color
        for i in range(len(visor))
    ]
    draw_cells(base_x, vy, visor, v_colors)

    cy = base_y + 2 * cell_h
    c_colors = [
        body_color if (i < 2 or i >= len(chin) - 2) else mood_color
        for i in range(len(chin))
    ]
    draw_cells(base_x, cy, chin, c_colors)

    if show_caption:
        cap_y = origin_y + 5 * cell_h + 4
        tw = draw.textlength(caption, font=bold)
        cx = origin_x + (stage_w - tw) / 2
        draw.text((cx, cap_y), caption, font=bold, fill=mood_color)


def quantize_frame(img: Image.Image) -> Image.Image:
    return img.quantize(colors=128, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE)


def save_gif(frames, path: Path, durations, loop=0):
    qframes = [quantize_frame(f) for f in frames]
    qframes[0].save(
        path,
        save_all=True,
        append_images=qframes[1:],
        duration=durations,
        loop=loop,
        optimize=False,
        disposal=2,
    )


def build_hero_gif():
    w, h = 980, 524
    fonts = load_fonts(15)
    small_fonts = load_fonts(13)
    reg, _ = fonts

    shell_error = [
        ([("maxim@linux:~$ ", SUCCESS), ("systemctl start nginx", TEXT)], False),
        (
            [
                (
                    "Job for nginx.service failed because the control process exited with error code.",
                    ERROR,
                )
            ],
            False,
        ),
        (
            [
                (
                    'See "systemctl status nginx.service" and "journalctl -xeu nginx.service".',
                    MUTED,
                )
            ],
            False,
        ),
    ]
    prompt_full = "check the error above and fix nginx"
    vexo_line = [("maxim@linux:~$ ", SUCCESS), ("vexo", TEXT)]
    frames = []
    durations = []

    # 1. Shell prompt typing `vexo`
    for i in range(1, 5):
        typed = "vexo"[:i]
        lines = shell_error + [([("maxim@linux:~$ ", SUCCESS), (typed, TEXT)], False)]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(110)
    durations[-1] = 340

    # 2. Inline composer with header + living Vex typing/tracking
    for idx, i in enumerate(range(0, len(prompt_full) + 1, 5)):
        sub = prompt_full[:i]
        img = compose_base(shell_error + [(vexo_line, False)], w, h, fonts)
        draw = ImageDraw.Draw(img)
        y0 = 50 + (len(shell_error) + 1) * 24
        draw.text((24, y0), "◆ ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 18, y0), "vexo", font=fonts[1], fill=ACCENT)
        draw.text((24 + 64, y0), "· nemotron-3.5-super-vl", font=reg, fill=MUTED)
        draw.text((24, y0 + 24), "┃ ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 18, y0 + 24), "› ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 36, y0 + 24), sub, font=reg, fill=TEXT)
        draw.text((24 + 18, y0 + 5 * 24), "enter send · esc exit", font=reg, fill=MUTED)
        # Place mascot in right stage (w >= 640 -> right stage cols 0..18 at x = w - 18*12 - 20)
        draw_mascot_stage(
            draw,
            origin_x=w - 18 * 12 - 22,
            origin_y=y0 - 4,
            mood="typing",
            tick=idx,
            fonts=small_fonts,
            col_w=12,
            row_h=17,
            show_caption=True,
        )
        frames.append(img)
        durations.append(55)
    durations[-1] = 380

    # 3. Working: thinking... + travelling rail + orbiting mascot
    for tick in range(4):
        ell = "." * (tick % 4)
        img = compose_base(shell_error + [(vexo_line, False)], w, h, fonts)
        draw = ImageDraw.Draw(img)
        y0 = 50 + (len(shell_error) + 1) * 24
        rows = [
            ("thinking", f"{['·', '•', '●', '•'][tick]} thinking{ell} · 1.2s", ACCENT, True),
            ("todo", "todo ━━──── 0/3 · Inspect nginx config", MUTED, False),
            ("thought", "  Reading error logs and server_name directive...", DIM, False),
            ("hint", "ctrl+o details · esc cancel", MUTED, False),
        ]
        for r_i, (kind, txt, col, bold_f) in enumerate(rows):
            ry = y0 + r_i * 24
            if kind != "hint":
                rail_col = ACCENT if r_i == (tick % 3) else RAIL_DIM
                draw.text((24, ry), "┃ ", font=fonts[1], fill=rail_col)
                draw.text((24 + 24, ry), txt, font=fonts[1] if bold_f else reg, fill=col)
            else:
                draw.text((24 + 18, ry), txt, font=reg, fill=col)
        draw_mascot_stage(
            draw,
            origin_x=w - 18 * 12 - 22,
            origin_y=y0 - 4,
            mood="thinking",
            tick=tick,
            fonts=small_fonts,
            col_w=12,
            row_h=18,
            show_caption=True,
        )
        frames.append(img)
        durations.append(180)

    # 4. Semantic tool badges + file editing wink
    for tick in range(3):
        img = compose_base(shell_error + [(vexo_line, False)], w, h, fonts)
        draw = ImageDraw.Draw(img)
        y0 = 50 + (len(shell_error) + 1) * 24
        draw.text((24, y0), "┃ ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 24, y0), "● vexo · 2.4s", font=fonts[1], fill=ACCENT)
        draw.text((24, y0 + 24), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text(
            (24 + 24, y0 + 24),
            "todo ━━━╸── 1/3 · Fix syntax in nginx.conf",
            font=reg,
            fill=MUTED,
        )
        draw.text((24, y0 + 48), "┃ ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 24, y0 + 48), "✓ ", font=fonts[1], fill=SUCCESS)
        draw.text((24 + 48, y0 + 48), "logs ", font=fonts[1], fill=FIND_BADGE)
        draw.text((24 + 96, y0 + 48), "Reading recent terminal output", font=reg, fill=TEXT)
        draw.text((24, y0 + 72), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text((24 + 24, y0 + 72), "✓ ", font=fonts[1], fill=SUCCESS)
        draw.text((24 + 48, y0 + 72), "ctx  ", font=fonts[1], fill=FIND_BADGE)
        draw.text(
            (24 + 96, y0 + 72),
            "Searching indexed context: server_name",
            font=reg,
            fill=TEXT,
        )
        draw.text((24, y0 + 96), "┃ ", font=fonts[1], fill=ACCENT)
        sp = ["·", "•", "●"][tick % 3]
        draw.text((24 + 24, y0 + 96), f"{sp} ", font=fonts[1], fill=WARNING)
        draw.text((24 + 48, y0 + 96), "file ", font=fonts[1], fill=FILE_BADGE)
        draw.text((24 + 96, y0 + 96), "Editing /etc/nginx/nginx.conf", font=reg, fill=TEXT)
        draw.text((24 + 18, y0 + 120), "ctrl+o details · esc cancel", font=reg, fill=MUTED)
        draw_mascot_stage(
            draw,
            origin_x=w - 18 * 12 - 22,
            origin_y=y0 - 4,
            mood="editing",
            tick=tick,
            fonts=small_fonts,
            col_w=12,
            row_h=18,
            show_caption=True,
        )
        frames.append(img)
        durations.append(190)

    # 5. Amber alert confirmation modal with Vex `confirm`
    for tick in range(3):
        img = compose_base(shell_error + [(vexo_line, False)], w, h, fonts)
        draw = ImageDraw.Draw(img)
        y0 = 50 + (len(shell_error) + 1) * 24
        draw.text((24, y0), "┃ ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 24, y0), "● vexo · 3.1s", font=fonts[1], fill=ACCENT)
        draw.text((24, y0 + 24), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text(
            (24 + 24, y0 + 24),
            "todo ━━━━╸─ 2/3 · Verify nginx config",
            font=reg,
            fill=MUTED,
        )
        draw.text((24, y0 + 48), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text((24 + 24, y0 + 48), "✓ ", font=fonts[1], fill=SUCCESS)
        draw.text((24 + 48, y0 + 48), "file ", font=fonts[1], fill=FILE_BADGE)
        draw.text((24 + 96, y0 + 48), "Edited /etc/nginx/nginx.conf", font=reg, fill=TEXT)
        draw.text((24, y0 + 72), "⚠ ", font=fonts[1], fill=WARNING)
        draw.text((24 + 18, y0 + 72), "Confirmation required", font=fonts[1], fill=WARNING)
        draw.text((24, y0 + 96), "│ ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 18, y0 + 96), "Remove stray semicolon in nginx.conf", font=reg, fill=TEXT)
        draw.text((24, y0 + 120), "│ ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 18, y0 + 120), "- L14: server_name example.local;;", font=reg, fill=ERROR)
        draw.text((24, y0 + 144), "│ ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 18, y0 + 144), "+ L14: server_name example.local;", font=reg, fill=SUCCESS)
        draw.text((24 + 18, y0 + 168), "[y] run  [s] command  [n] cancel", font=fonts[1], fill=ACCENT)
        draw_mascot_stage(
            draw,
            origin_x=w - 18 * 12 - 22,
            origin_y=y0 - 4,
            mood="confirm",
            tick=tick,
            fonts=small_fonts,
            col_w=12,
            row_h=18,
            show_caption=True,
        )
        frames.append(img)
        durations.append(240)

    # 6. Bash verification with `>_` spark
    for tick in range(3):
        img = compose_base(shell_error + [(vexo_line, False)], w, h, fonts)
        draw = ImageDraw.Draw(img)
        y0 = 50 + (len(shell_error) + 1) * 24
        draw.text((24, y0), "┃ ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 24, y0), "● vexo · 4.1s", font=fonts[1], fill=ACCENT)
        draw.text((24, y0 + 24), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text(
            (24 + 24, y0 + 24),
            "todo ━━━━━━ 3/3 · complete",
            font=reg,
            fill=SUCCESS,
        )
        draw.text((24, y0 + 48), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text((24 + 24, y0 + 48), "✓ ", font=fonts[1], fill=SUCCESS)
        draw.text((24 + 48, y0 + 48), "logs ", font=fonts[1], fill=FIND_BADGE)
        draw.text((24 + 96, y0 + 48), "Reading recent terminal output", font=reg, fill=TEXT)
        draw.text((24, y0 + 72), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text((24 + 24, y0 + 72), "✓ ", font=fonts[1], fill=SUCCESS)
        draw.text((24 + 48, y0 + 72), "file ", font=fonts[1], fill=FILE_BADGE)
        draw.text((24 + 96, y0 + 72), "Edited /etc/nginx/nginx.conf", font=reg, fill=TEXT)
        draw.text((24, y0 + 96), "┃ ", font=fonts[1], fill=ACCENT)
        sp = ["·", "•", "●"][tick % 3]
        draw.text((24 + 24, y0 + 96), f"{sp} ", font=fonts[1], fill=WARNING)
        draw.text((24 + 48, y0 + 96), "bash ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 96, y0 + 96), "Testing nginx config", font=reg, fill=TEXT)
        draw.text((24 + 18, y0 + 120), "ctrl+o details · esc cancel", font=reg, fill=MUTED)
        draw_mascot_stage(
            draw,
            origin_x=w - 18 * 12 - 22,
            origin_y=y0 - 4,
            mood="bash",
            tick=tick,
            fonts=small_fonts,
            col_w=12,
            row_h=18,
            show_caption=True,
        )
        frames.append(img)
        durations.append(190)

    # 7. Brief celebration hop before collapse
    for tick in range(3):
        img = compose_base(shell_error + [(vexo_line, False)], w, h, fonts)
        draw = ImageDraw.Draw(img)
        y0 = 50 + len(shell_error) * 24
        draw.text((24, y0), "┃ ", font=fonts[1], fill=SUCCESS)
        draw.text((24 + 24, y0), "✓ vexo · 4.2s", font=fonts[1], fill=SUCCESS)
        draw.text((24, y0 + 24), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text(
            (24 + 24, y0 + 24),
            "todo ━━━━━━ 3/3 · complete",
            font=reg,
            fill=SUCCESS,
        )
        draw.text((24, y0 + 48), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text((24 + 24, y0 + 48), "✓ ", font=fonts[1], fill=SUCCESS)
        draw.text((24 + 48, y0 + 48), "bash ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 96, y0 + 48), "Testing nginx config", font=reg, fill=TEXT)
        draw.text((24, y0 + 72), "┃ ", font=fonts[1], fill=SUCCESS)
        draw.text(
            (24 + 24, y0 + 72),
            "✓ nginx: configuration file /etc/nginx/nginx.conf test is successful",
            font=reg,
            fill=SUCCESS,
        )
        draw_mascot_stage(
            draw,
            origin_x=w - 18 * 12 - 22,
            origin_y=y0 - 4,
            mood="celebrate",
            tick=tick,
            fonts=small_fonts,
            col_w=12,
            row_h=18,
            show_caption=True,
        )
        frames.append(img)
        durations.append(140)

    # 8. Collapsed final summary card
    summary_lines = shell_error + [
        (vexo_line, False),
        ([("◆ ", ACCENT), ("vexo", ACCENT, True), (" · done (4.2s)", MUTED)], False),
        (
            [
                (
                    "  Fixed nginx: removed the stray semicolon in /etc/nginx/nginx.conf:14",
                    TEXT,
                )
            ],
            False,
        ),
        (
            [
                (
                    "  and verified the config before restarting the service.",
                    TEXT,
                )
            ],
            False,
        ),
        (
            [
                (
                    "  · 5 steps (logs, ctx, file, bash ×2) · saved 48 KB ctx · vexo trace #1",
                    MUTED,
                )
            ],
            False,
        ),
        ([("maxim@linux:~$ ", SUCCESS)], False),
    ]
    frames.append(compose_base(summary_lines, w, h, fonts))
    durations.append(2600)

    save_gif(frames, ASSETS / "vexo-hero.gif", durations)
    frames[8].save(SCRATCH / "hero_composer.png")
    frames[14].save(SCRATCH / "hero_working.png")
    frames[-1].save(SCRATCH / "hero_summary.png")


def build_todo_web_gif():
    w, h = 980, 472
    fonts = load_fonts(15)
    small_fonts = load_fonts(13)
    reg, _ = fonts
    vexo_line = [("maxim@linux:~$ ", SUCCESS), ("vexo", TEXT)]
    frames = []
    durations = []

    # 1. Composer opened
    img = compose_base([(vexo_line, False)], w, h, fonts)
    draw = ImageDraw.Draw(img)
    y0 = 74
    draw.text((24, y0), "◆ ", font=fonts[1], fill=ACCENT)
    draw.text((24 + 18, y0), "vexo", font=fonts[1], fill=ACCENT)
    draw.text((24 + 64, y0), "· nemotron-3.5-super-vl", font=reg, fill=MUTED)
    draw.text((24, y0 + 24), "┃ ", font=fonts[1], fill=ACCENT)
    draw.text((24 + 18, y0 + 24), "› ", font=fonts[1], fill=ACCENT)
    draw.text(
        (24 + 36, y0 + 24),
        "research ratatui inline TUI and update README",
        font=reg,
        fill=TEXT,
    )
    draw.text((24 + 18, y0 + 5 * 24), "enter send · esc exit", font=reg, fill=MUTED)
    draw_mascot_stage(
        draw,
        origin_x=w - 18 * 12 - 22,
        origin_y=y0 - 4,
        mood="typing",
        tick=1,
        fonts=small_fonts,
        col_w=12,
        row_h=17,
        show_caption=True,
    )
    frames.append(img)
    durations.append(700)

    # 2. Web radar search + live todo bar
    for tick in range(3):
        img = compose_base([(vexo_line, False)], w, h, fonts)
        draw = ImageDraw.Draw(img)
        y0 = 74
        draw.text((24, y0), "┃ ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 24, y0), "● vexo · 1.4s", font=fonts[1], fill=ACCENT)
        draw.text((24, y0 + 24), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text(
            (24 + 24, y0 + 24),
            "todo ━━╸─── 1/4 · Search web for Ratatui docs",
            font=reg,
            fill=MUTED,
        )
        draw.text((24, y0 + 48), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text((24 + 24, y0 + 48), "✓ ", font=fonts[1], fill=SUCCESS)
        draw.text((24 + 48, y0 + 48), "todo ", font=fonts[1], fill=SUCCESS)
        draw.text((24 + 96, y0 + 48), "Updating task checklist", font=reg, fill=TEXT)
        draw.text((24, y0 + 72), "┃ ", font=fonts[1], fill=ACCENT)
        sp = ["·", "•", "●"][tick % 3]
        draw.text((24 + 24, y0 + 72), f"{sp} ", font=fonts[1], fill=WARNING)
        draw.text((24 + 48, y0 + 72), "web  ", font=fonts[1], fill=WEB_BADGE)
        draw.text((24 + 96, y0 + 72), "Searching web: ratatui inline viewport", font=reg, fill=TEXT)
        draw.text((24 + 18, y0 + 96), "ctrl+o details · esc cancel", font=reg, fill=MUTED)
        draw_mascot_stage(
            draw,
            origin_x=w - 18 * 12 - 22,
            origin_y=y0 - 4,
            mood="web",
            tick=tick,
            fonts=small_fonts,
            col_w=12,
            row_h=18,
            show_caption=True,
        )
        frames.append(img)
        durations.append(210)

    # 3. Expanded todo + ctx_search scanner (`▸ ▸`)
    for tick in range(3):
        img = compose_base([(vexo_line, False)], w, h, fonts)
        draw = ImageDraw.Draw(img)
        y0 = 74
        draw.text((24, y0), "┃ ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 24, y0), "● vexo · 3.0s", font=fonts[1], fill=ACCENT)
        draw.text((24, y0 + 24), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text(
            (24 + 24, y0 + 24),
            "todo ━━━━╸─ 2/4 · Fetch and index Ratatui docs",
            font=reg,
            fill=MUTED,
        )
        draw.text((24, y0 + 48), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text((24 + 48, y0 + 48), "✓ ", font=fonts[1], fill=SUCCESS)
        draw.text((24 + 72, y0 + 48), "Search web for Ratatui docs", font=reg, fill=TEXT)
        draw.text((24, y0 + 72), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text((24 + 48, y0 + 72), "● ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 72, y0 + 72), "Fetch and index Ratatui docs", font=fonts[1], fill=ACCENT)
        draw.text((24, y0 + 96), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text((24 + 48, y0 + 96), "○ ", font=fonts[1], fill=MUTED)
        draw.text((24 + 72, y0 + 96), "Update README section", font=reg, fill=MUTED)
        draw.text((24, y0 + 120), "┃ ", font=fonts[1], fill=ACCENT)
        sp = ["·", "•", "●"][tick % 3]
        draw.text((24 + 24, y0 + 120), f"{sp} ", font=fonts[1], fill=WARNING)
        draw.text((24 + 48, y0 + 120), "ctx  ", font=fonts[1], fill=FIND_BADGE)
        draw.text(
            (24 + 96, y0 + 120),
            "Searching indexed context: inline viewport",
            font=reg,
            fill=TEXT,
        )
        draw.text((24 + 18, y0 + 144), "ctrl+o details · esc cancel", font=reg, fill=MUTED)
        draw_mascot_stage(
            draw,
            origin_x=w - 18 * 12 - 22,
            origin_y=y0 - 4,
            mood="find",
            tick=tick,
            fonts=small_fonts,
            col_w=12,
            row_h=18,
            show_caption=True,
        )
        frames.append(img)
        durations.append(210)

    # 4. Recursive fetch + edit_file wink
    for tick in range(3):
        img = compose_base([(vexo_line, False)], w, h, fonts)
        draw = ImageDraw.Draw(img)
        y0 = 74
        draw.text((24, y0), "┃ ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 24, y0), "● vexo · 5.4s", font=fonts[1], fill=ACCENT)
        draw.text((24, y0 + 24), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text(
            (24 + 24, y0 + 24),
            "todo ━━━━━━━━ 4/4 · Update README section",
            font=reg,
            fill=SUCCESS,
        )
        draw.text((24, y0 + 48), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text((24 + 24, y0 + 48), "✓ ", font=fonts[1], fill=SUCCESS)
        draw.text((24 + 48, y0 + 48), "web  ", font=fonts[1], fill=WEB_BADGE)
        draw.text(
            (24 + 96, y0 + 48),
            "Fetching docs.rs/ratatui (depth 2)",
            font=reg,
            fill=TEXT,
        )
        draw.text((24, y0 + 72), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text((24 + 24, y0 + 72), "✓ ", font=fonts[1], fill=SUCCESS)
        draw.text((24 + 48, y0 + 72), "ctx  ", font=fonts[1], fill=FIND_BADGE)
        draw.text((24 + 96, y0 + 72), "Indexed 31 KB docs into ctx_1", font=reg, fill=TEXT)
        draw.text((24, y0 + 96), "┃ ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 24, y0 + 96), "● ", font=fonts[1], fill=ACCENT)
        draw.text((24 + 48, y0 + 96), "file ", font=fonts[1], fill=FILE_BADGE)
        draw.text((24 + 96, y0 + 96), "Editing README.md", font=reg, fill=TEXT)
        draw.text((24, y0 + 120), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text(
            (24 + 24, y0 + 120),
            "- Built with ratatui inline viewport",
            font=reg,
            fill=ERROR,
        )
        draw.text((24, y0 + 144), "┃ ", font=fonts[1], fill=RAIL_DIM)
        draw.text(
            (24 + 24, y0 + 144),
            "+ Built with ratatui 0.30 synchronized output",
            font=reg,
            fill=SUCCESS,
        )
        draw_mascot_stage(
            draw,
            origin_x=w - 18 * 12 - 22,
            origin_y=y0 - 4,
            mood="editing",
            tick=tick,
            fonts=small_fonts,
            col_w=12,
            row_h=18,
            show_caption=True,
        )
        frames.append(img)
        durations.append(230)

    # 5. Collapsed summary
    summary = [
        (vexo_line, False),
        ([("◆ ", ACCENT), ("vexo", ACCENT, True), (" · done (6.8s)", MUTED)], False),
        (
            [
                (
                    "  Researched Ratatui inline viewport docs recursively and updated README.md",
                    TEXT,
                )
            ],
            False,
        ),
        ([("  with the verified API details.", TEXT)], False),
        (
            [
                (
                    "  · 5 steps (web ×2, ctx, file, todo) · saved 31 KB ctx · vexo trace #14",
                    MUTED,
                )
            ],
            False,
        ),
        ([("maxim@linux:~$ ", SUCCESS)], False),
    ]
    frames.append(compose_base(summary, w, h, fonts))
    durations.append(2600)

    save_gif(frames, ASSETS / "vexo-todo-web.gif", durations)
    frames[5].save(SCRATCH / "todo_web_working.png")
    frames[-1].save(SCRATCH / "todo_web_summary.png")


def build_update_gif():
    w, h = 980, 232
    fonts = load_fonts(15)
    small_fonts = load_fonts(13)
    reg, _ = fonts
    frames = []
    durations = []

    base = [
        ([("maxim@linux:~$ ", SUCCESS), ("vexo", TEXT)], False),
        ([("◆ ", ACCENT), ("v0.0.4 available (current v0.0.3)", ACCENT, True)], False),
        ([("  ", MUTED), ("[y] update  [n] skip", MUTED)], False),
    ]
    img = compose_base(base, w, h, fonts)
    draw = ImageDraw.Draw(img)
    draw_mascot_stage(
        draw,
        origin_x=w - 18 * 12 - 22,
        origin_y=46,
        mood="awake",
        tick=0,
        fonts=small_fonts,
        col_w=12,
        row_h=18,
        show_caption=True,
    )
    frames.append(img)
    durations.append(900)

    for tick in range(4):
        sp = ["·", "•", "●", "•"][tick % 4]
        lines = [
            ([("maxim@linux:~$ ", SUCCESS), ("vexo", TEXT)], False),
            ([("◆ ", ACCENT), ("v0.0.4 available (current v0.0.3)", ACCENT, True)], False),
            ([("  ", WARNING), (f"{sp} Downloading and verifying SHA256...", WARNING)], False),
        ]
        img = compose_base(lines, w, h, fonts)
        draw = ImageDraw.Draw(img)
        draw_mascot_stage(
            draw,
            origin_x=w - 18 * 12 - 22,
            origin_y=46,
            mood="updating",
            tick=tick,
            fonts=small_fonts,
            col_w=12,
            row_h=18,
            show_caption=True,
        )
        frames.append(img)
        durations.append(180)

    for tick in range(3):
        done_lines = [
            ([("maxim@linux:~$ ", SUCCESS), ("vexo", TEXT)], False),
            ([("◆ ", ACCENT), ("v0.0.4 available (current v0.0.3)", ACCENT, True)], False),
            ([("  ", SUCCESS), ("✓ Updated to v0.0.4.", SUCCESS)], False),
            ([("  ", MUTED), ("enter continue", MUTED)], False),
        ]
        img = compose_base(done_lines, w, h, fonts)
        draw = ImageDraw.Draw(img)
        draw_mascot_stage(
            draw,
            origin_x=w - 18 * 12 - 22,
            origin_y=46,
            mood="celebrate",
            tick=tick,
            fonts=small_fonts,
            col_w=12,
            row_h=18,
            show_caption=True,
        )
        frames.append(img)
        durations.append(170)

    durations[-1] = 2200
    save_gif(frames, ASSETS / "vexo-update.gif", durations)
    frames[2].save(SCRATCH / "update_prompt.png")
    frames[-1].save(SCRATCH / "update_done.png")


def build_mascot_gif():
    w, h = 980, 248
    fonts = load_fonts(14)
    small_fonts = load_fonts(13)
    label_fonts = load_fonts(11)
    reg, _ = fonts
    bold = label_fonts[1]

    img = Image.new("RGB", (w, h), BG)
    draw = ImageDraw.Draw(img)
    draw.rounded_rectangle([1, 1, w - 2, h - 2], radius=14, fill=BG, outline=BORDER, width=2)

    title = "vexo · reactive inline terminal companion"
    tw = draw.textlength(title, font=reg)
    draw.text(((w - tw) / 2, 14), title, font=reg, fill=MUTED)
    draw.line([24, 42, w - 24, 42], fill=BORDER, width=1)

    cards = [
        ("idle", "blink & glance", ACCENT),
        ("typing", "tracks cursor", ACCENT),
        ("sleepy", "wakes on key", MUTED),
        ("web", "radar waves", WEB_BADGE),
        ("bash", "shell sparks", WARNING),
        ("celebrate", "victory hop", SUCCESS),
    ]

    margin_x = 24
    gap = 10
    card_w = (w - margin_x * 2 - gap * (len(cards) - 1)) // len(cards)
    card_y = 54
    card_h = 174

    for i, (mood, _sub, accent) in enumerate(cards):
        cx = margin_x + i * (card_w + gap)
        draw.rounded_rectangle(
            [cx, card_y, cx + card_w, card_y + card_h],
            radius=10,
            fill=CARD_BG,
            outline=(34, 42, 56),
            width=1,
        )
        draw.ellipse([cx + 10, card_y + 10, cx + 16, card_y + 16], fill=accent)

    base_frame = img.copy()
    cell_w = max(1, int(round(draw.textlength("█", font=small_fonts[1]))))

    frames = []
    durations = []
    total_ticks = 12
    for tick in range(total_ticks):
        frame = base_frame.copy()
        d = ImageDraw.Draw(frame)
        for i, (mood, sub, _accent) in enumerate(cards):
            cx = margin_x + i * (card_w + gap)
            ox = cx + (card_w - 18 * cell_w) // 2
            oy = card_y + 28
            draw_mascot_stage(
                d,
                origin_x=ox,
                origin_y=oy,
                mood=mood,
                tick=tick,
                fonts=small_fonts,
                show_caption=True,
            )
            sw = d.textlength(sub, font=bold)
            d.text((cx + (card_w - sw) / 2, card_y + card_h - 20), sub, font=bold, fill=MUTED)
        frames.append(frame)
        durations.append(350 if tick == 0 else 130)

    save_gif(frames, ASSETS / "vexo-mascot.gif", durations)
    frames[2].save(SCRATCH / "mascot_strip.png")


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


if __name__ == "__main__":
    build_hero_gif()
    build_todo_web_gif()
    build_update_gif()
    build_mascot_gif()
    build_context_mode_svg()
    print("Rendered v0.0.3 assets")
