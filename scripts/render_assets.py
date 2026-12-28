#!/usr/bin/env python3
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
ASSETS.mkdir(parents=True, exist_ok=True)
SCRATCH = Path("/home/maxim/.gemini/antigravity/brain/799d0248-0bf0-4ccc-ab79-b273ffd8fb9c/scratch")
SCRATCH.mkdir(parents=True, exist_ok=True)

FONT_REG = "/home/maxim/.local/share/fonts/jetbrains-mono-nerd/JetBrainsMonoNerdFont-Regular.ttf"
FONT_BOLD = "/home/maxim/.local/share/fonts/jetbrains-mono-nerd/JetBrainsMonoNerdFont-Bold.ttf"

BG = (14, 17, 23)
CHROME_BG = (22, 27, 34)
BORDER = (48, 54, 61)
TEXT = (230, 237, 243)
MUTED = (139, 148, 158)
DIM = (96, 106, 119)
ACCENT = (86, 212, 221)
SUCCESS = (86, 211, 146)
WARNING = (238, 186, 88)
ERROR = (242, 114, 114)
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

    draw.rounded_rectangle([1, 1, width - 2, height - 2], radius=12, fill=BG, outline=BORDER, width=2)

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


def compose_base(lines, width: int, height: int, fonts, title="maxim@linux: ~"):
    img = draw_window(width, height, title, fonts)
    draw = ImageDraw.Draw(img)
    reg, bold = fonts
    y = 54
    lh = 25
    for segments, use_bold in lines:
        f = bold if use_bold else reg
        x = 24
        for seg in segments:
            text, color = seg[0], seg[1]
            if len(seg) > 2 and isinstance(seg[2], bool):
                sf = bold if seg[2] else reg
            else:
                sf = f
            draw.text((x, y), text, font=sf, fill=color)
            x += draw.textlength(text, font=sf)
        y += lh
    return img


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
    w, h = 940, 488
    fonts = load_fonts(16)

    shell_error = [
        ([("maxim@linux:~$ ", SUCCESS), ("systemctl start nginx", TEXT)], False),
        ([("Job for nginx.service failed because the control process exited with error code.", ERROR)], False),
        ([('See "systemctl status nginx.service" and "journalctl -xeu nginx.service".', MUTED)], False),
    ]
    prompt_full = "check the error above and fix nginx"
    frames = []
    durations = []

    # 1. Type `vexo`
    for i in range(1, 5):
        typed = "vexo"[:i]
        lines = shell_error + [([("maxim@linux:~$ ", SUCCESS), (typed, TEXT)], False)]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(140)
    durations[-1] = 420

    # 2. Inline composer appears and user types request
    for i in range(0, len(prompt_full) + 1, 4):
        sub = prompt_full[:i]
        lines = shell_error + [
            ([("maxim@linux:~$ ", SUCCESS), ("vexo", TEXT)], False),
            ([("┃ ", ACCENT), ("› ", ACCENT), (sub, TEXT)], False),
            ([("  ", MUTED), ("enter send · esc exit", MUTED)], False),
        ]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(50)
    durations[-1] = 420

    # 3. Working phase: thinking... -> logs -> bash
    vexo_line = [("maxim@linux:~$ ", SUCCESS), ("vexo", TEXT)]
    for tick in range(4):
        ell = "" if tick == 0 else "." * tick
        lines = shell_error + [
            (vexo_line, False),
            ([("┃ ", ACCENT), ("● ", ACCENT), (f"thinking{ell}", ACCENT, True)], False),
            ([("┃ ", DIM), ("  ", DIM), ("Checking recent nginx logs and config...", DIM)], False),
            ([("  ", MUTED), ("ctrl+o details · esc cancel", MUTED)], False),
        ]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(170)

    for tick in range(2):
        sp = ["·", "•", "●", "•"][tick % 4]
        lines = shell_error + [
            (vexo_line, False),
            ([("┃ ", ACCENT), ("● ", ACCENT), ("vexo", ACCENT, True)], False),
            ([("┃ ", ACCENT), ("✓ ", SUCCESS), ("logs ", ACCENT), ("Reading recent terminal output", TEXT)], False),
            ([("┃ ", ACCENT), (f"{sp} ", WARNING), ("bash ", ACCENT), ("Checking nginx config syntax", TEXT)], False),
            ([("  ", MUTED), ("ctrl+o details · esc cancel", MUTED)], False),
        ]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(170)

    # 4. Inline confirmation (y/s/n)
    for _ in range(3):
        lines = shell_error + [
            (vexo_line, False),
            ([("┃ ", ACCENT), ("● ", ACCENT), ("vexo", ACCENT, True)], False),
            ([("┃ ", ACCENT), ("✓ ", SUCCESS), ("logs ", ACCENT), ("Reading recent terminal output", TEXT)], False),
            ([("┃ ", ACCENT), ("✓ ", SUCCESS), ("bash ", ACCENT), ("Checking nginx config syntax", TEXT)], False),
            ([("⚠ ", WARNING), ("Confirmation required", WARNING, True)], False),
            ([("│ ", ACCENT), ("Fix stray semicolon in nginx.conf and restart nginx", TEXT)], False),
            ([("  ", MUTED), ("[y] run  [s] command  [n] cancel", ACCENT)], False),
        ]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(220)

    # 5. Executing final step
    for tick in range(3):
        sp = ["·", "•", "●", "•"][tick % 4]
        lines = shell_error + [
            (vexo_line, False),
            ([("┃ ", ACCENT), ("● ", ACCENT), ("vexo", ACCENT, True)], False),
            ([("┃ ", ACCENT), ("✓ ", SUCCESS), ("logs ", ACCENT), ("Reading recent terminal output", TEXT)], False),
            ([("┃ ", ACCENT), ("✓ ", SUCCESS), ("bash ", ACCENT), ("Checking nginx config syntax", TEXT)], False),
            ([("┃ ", ACCENT), (f"{sp} ", WARNING), ("bash ", ACCENT), ("Fixing nginx config and restarting", TEXT)], False),
            ([("  ", MUTED), ("ctrl+o details · esc cancel", MUTED)], False),
        ]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(170)

    # 6. Collapsed final summary card
    summary_lines = shell_error + [
        (vexo_line, False),
        ([("◆ ", ACCENT), ("vexo", ACCENT, True), (" · done (4.2s)", MUTED)], False),
        ([("  Fixed nginx: removed the stray semicolon in /etc/nginx/nginx.conf:14", TEXT)], False),
        ([("  and restarted the service.", TEXT)], False),
        ([("  · 3 steps (logs, bash ×2) · vexo trace #1", MUTED)], False),
        ([("maxim@linux:~$ ", SUCCESS)], False),
    ]
    frames.append(compose_base(summary_lines, w, h, fonts))
    durations.append(2600)

    save_gif(frames, ASSETS / "vexo-hero.gif", durations)
    frames[len(frames) // 2].save(SCRATCH / "hero_working.png")
    frames[-1].save(SCRATCH / "hero_summary.png")


def build_update_gif():
    w, h = 940, 224
    fonts = load_fonts(16)

    frames = []
    durations = []

    # Frame 1: Update prompt with 2 choices only
    base = [
        ([("maxim@linux:~$ ", SUCCESS), ("vexo", TEXT)], False),
        ([("◆ ", ACCENT), ("v0.0.2 available (current v0.0.1)", ACCENT, True)], False),
        ([("  ", MUTED), ("[y] update  [n] skip", MUTED)], False),
    ]
    frames.append(compose_base(base, w, h, fonts))
    durations.append(950)

    # Frame 2: Verifying and installing
    for tick in range(3):
        sp = ["·", "•", "●", "•"][tick % 4]
        lines = [
            ([("maxim@linux:~$ ", SUCCESS), ("vexo", TEXT)], False),
            ([("◆ ", ACCENT), ("v0.0.2 available (current v0.0.1)", ACCENT, True)], False),
            ([("  ", WARNING), (f"{sp} Downloading and verifying SHA256...", WARNING)], False),
        ]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(180)

    # Frame 3: Updated
    done_lines = [
        ([("maxim@linux:~$ ", SUCCESS), ("vexo", TEXT)], False),
        ([("◆ ", ACCENT), ("v0.0.2 available (current v0.0.1)", ACCENT, True)], False),
        ([("  ", SUCCESS), ("✓ Updated to v0.0.2.", SUCCESS)], False),
        ([("  ", MUTED), ("enter continue", MUTED)], False),
    ]
    frames.append(compose_base(done_lines, w, h, fonts))
    durations.append(2400)

    save_gif(frames, ASSETS / "vexo-update.gif", durations)
    frames[0].save(SCRATCH / "update_prompt.png")
    frames[-1].save(SCRATCH / "update_done.png")


def build_prompt_budget_svg():
    svg = """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 920 310" width="920" height="310">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#0e1117"/>
      <stop offset="100%" stop-color="#161b22"/>
    </linearGradient>
  </defs>
  <rect width="920" height="310" rx="14" fill="url(#bg)" stroke="#30363d" stroke-width="2"/>

  <text x="28" y="38" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">Baseline context budget before the first message</text>
  <text x="28" y="60" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13">System prompt plus tool definitions, estimated tokens</text>

  <text x="28" y="102" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="14" font-weight="700">vexo</text>
  <rect x="128" y="84" width="110" height="24" rx="6" fill="#56d4dd"/>
  <text x="254" y="102" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13">~480 tokens</text>

  <text x="28" y="142" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="14" font-weight="700">heavy</text>
  <text x="28" y="162" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="14" font-weight="700">agent</text>
  <rect x="128" y="124" width="480" height="36" rx="6" fill="#2d2618" stroke="#eeba58" stroke-width="1.5"/>
  <rect x="608" y="124" width="200" height="36" rx="6" fill="#2d2618" stroke="#eeba58" stroke-width="1.5" stroke-dasharray="6 5"/>
  <text x="146" y="147" fill="#eeba58" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13">5,000+ tokens</text>
  <text x="646" y="147" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12">up to 10,000</text>

  <line x1="28" y1="184" x2="892" y2="184" stroke="#30363d" stroke-width="1"/>

  <text x="28" y="212" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12" font-weight="700">ARCHITECTURE</text>

  <rect x="28" y="228" width="192" height="54" rx="8" fill="#161b22" stroke="#56d4dd" stroke-width="1.5"/>
  <text x="44" y="251" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13" font-weight="700">vexo-tui / cli</text>
  <text x="44" y="270" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">inline TUI + composer</text>

  <text x="228" y="260" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="14">&#x2194;</text>

  <rect x="244" y="228" width="228" height="54" rx="8" fill="#161b22" stroke="#56d392" stroke-width="1.5"/>
  <text x="260" y="251" fill="#56d392" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13" font-weight="700">vexo-protocol</text>
  <text x="260" y="270" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">events, summary, transport</text>

  <text x="478" y="260" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="14">&#x2194;</text>

  <rect x="496" y="228" width="192" height="54" rx="8" fill="#161b22" stroke="#56d4dd" stroke-width="1.5"/>
  <text x="512" y="251" fill="#56d4dd" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13" font-weight="700">vexo-core</text>
  <text x="512" y="270" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">agent, safety, sqlite</text>

  <text x="696" y="260" fill="#606a77" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="14">&#x2194;</text>

  <rect x="712" y="228" width="180" height="54" rx="8" fill="#141c24" stroke="#8b949e" stroke-width="1.5" stroke-dasharray="5 4"/>
  <text x="728" y="251" fill="#c9d1d9" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="13" font-weight="700">vexo-server</text>
  <text x="728" y="270" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11.5">HTTP + SSE</text>
</svg>
"""
    (ASSETS / "prompt-budget.svg").write_text(svg)


if __name__ == "__main__":
    build_hero_gif()
    build_update_gif()
    build_prompt_budget_svg()
    print("Rendered assets/vexo-hero.gif, assets/vexo-update.gif, assets/prompt-budget.svg")
