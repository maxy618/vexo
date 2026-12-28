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

BG = (13, 16, 22)
CHROME_BG = (21, 26, 35)
BORDER = (45, 52, 64)
TEXT = (232, 239, 246)
MUTED = (139, 148, 158)
DIM = (92, 102, 114)
ACCENT = (86, 212, 221)
SUCCESS = (86, 211, 146)
WARNING = (238, 186, 88)
ERROR = (244, 114, 114)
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


def compose_base(lines, width: int, height: int, fonts, title="maxim@linux: ~", line_height=25):
    img = draw_window(width, height, title, fonts)
    draw = ImageDraw.Draw(img)
    reg, bold = fonts
    y = 52
    for segments, use_bold in lines:
        f = bold if use_bold else reg
        x = 24
        for seg in segments:
            text, color = seg[0], seg[1]
            if len(seg) > 2 and isinstance(seg[2], bool):
                sf = bold if seg[2] else reg
            elif len(seg) > 2 and seg[2] is not None:
                sf = seg[2]
            else:
                sf = f
            draw.text((x, y), text, font=sf, fill=color)
            x += draw.textlength(text, font=sf)
        y += line_height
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
    w, h = 960, 512
    fonts = load_fonts(16)
    reg, _ = fonts

    shell_error = [
        ([("maxim@linux:~$ ", SUCCESS), ("systemctl start nginx", TEXT)], False),
        ([("Job for nginx.service failed because the control process exited with error code.", ERROR)], False),
        ([('See "systemctl status nginx.service" and "journalctl -xeu nginx.service".', MUTED)], False),
    ]
    prompt_full = "check the error above and fix nginx"
    vexo_line = [("maxim@linux:~$ ", SUCCESS), ("vexo", TEXT)]
    frames = []
    durations = []

    # 1. Shell prompt and typing `vexo`
    for i in range(1, 5):
        typed = "vexo"[:i]
        lines = shell_error + [([("maxim@linux:~$ ", SUCCESS), (typed, TEXT)], False)]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(120)
    durations[-1] = 360

    # 2. Inline composer appears and user types request
    for i in range(0, len(prompt_full) + 1, 4):
        sub = prompt_full[:i]
        lines = shell_error + [
            (vexo_line, False),
            ([("┃ ", ACCENT), ("› ", ACCENT), (sub, TEXT)], False),
            ([("  ", MUTED), ("enter send · esc exit", MUTED)], False),
        ]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(45)
    durations[-1] = 360

    # 3. Working: thinking... + live todo strip
    for tick in range(4):
        ell = "" if tick == 0 else "." * tick
        lines = shell_error + [
            (vexo_line, False),
            ([("┃ ", ACCENT), ("● ", ACCENT), (f"thinking{ell}", ACCENT, True)], False),
            ([("┃ ", MUTED), ("todo 0/3 · ", MUTED), ("Inspect nginx config", ACCENT)], False),
            ([("┃ ", DIM), ("  ", DIM), ("Reading error logs and server_name directive...", DIM)], False),
            ([("  ", MUTED), ("ctrl+o details · esc cancel", MUTED)], False),
        ]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(160)

    # 4. Context Mode + file edit step
    for tick in range(2):
        sp = ["·", "•", "●", "•"][tick % 4]
        lines = shell_error + [
            (vexo_line, False),
            ([("┃ ", ACCENT), ("● ", ACCENT), ("vexo", ACCENT, True)], False),
            ([("┃ ", MUTED), ("todo 1/3 · ", MUTED), ("Fix syntax in nginx.conf", ACCENT)], False),
            ([("┃ ", ACCENT), ("✓ ", SUCCESS), ("logs ", ACCENT), ("Reading recent terminal output", TEXT)], False),
            ([("┃ ", ACCENT), ("✓ ", SUCCESS), ("ctx  ", ACCENT), ("Searching indexed context: server_name", TEXT)], False),
            ([("┃ ", ACCENT), (f"{sp} ", WARNING), ("file ", ACCENT), ("Editing /etc/nginx/nginx.conf", TEXT)], False),
            ([("  ", MUTED), ("ctrl+o details · esc cancel", MUTED)], False),
        ]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(170)

    # 5. Inline diff confirmation
    for _ in range(3):
        lines = shell_error + [
            (vexo_line, False),
            ([("┃ ", ACCENT), ("● ", ACCENT), ("vexo", ACCENT, True)], False),
            ([("┃ ", MUTED), ("todo 2/3 · ", MUTED), ("Verify nginx config", ACCENT)], False),
            ([("┃ ", ACCENT), ("✓ ", SUCCESS), ("logs ", ACCENT), ("Reading recent terminal output", TEXT)], False),
            ([("┃ ", ACCENT), ("✓ ", SUCCESS), ("ctx  ", ACCENT), ("Searching indexed context: server_name", TEXT)], False),
            ([("⚠ ", WARNING), ("Confirmation required", WARNING, True)], False),
            ([("│ ", ACCENT), ("Remove stray semicolon in nginx.conf", TEXT)], False),
            ([("│ ", ACCENT), ("- L14: server_name example.local;;", ERROR)], False),
            ([("│ ", ACCENT), ("+ L14: server_name example.local;", SUCCESS)], False),
            ([("  ", MUTED), ("[y] run  [s] command  [n] cancel", ACCENT)], False),
        ]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(220)

    # 6. Final bash step after pressing y
    for tick in range(3):
        sp = ["·", "•", "●", "•"][tick % 4]
        lines = shell_error + [
            (vexo_line, False),
            ([("┃ ", ACCENT), ("● ", ACCENT), ("vexo", ACCENT, True)], False),
            ([("┃ ", MUTED), ("todo 3/3 · ", MUTED), ("Verify nginx config", ACCENT)], False),
            ([("┃ ", ACCENT), ("✓ ", SUCCESS), ("logs ", ACCENT), ("Reading recent terminal output", TEXT)], False),
            ([("┃ ", ACCENT), ("✓ ", SUCCESS), ("ctx  ", ACCENT), ("Searching indexed context: server_name", TEXT)], False),
            ([("┃ ", ACCENT), ("✓ ", SUCCESS), ("file ", ACCENT), ("Edited /etc/nginx/nginx.conf", TEXT)], False),
            ([("┃ ", ACCENT), (f"{sp} ", WARNING), ("bash ", ACCENT), ("Testing nginx config", TEXT)], False),
            ([("  ", MUTED), ("ctrl+o details · esc cancel", MUTED)], False),
        ]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(160)

    # 7. Collapsed final summary card
    summary_lines = shell_error + [
        (vexo_line, False),
        ([("◆ ", ACCENT), ("vexo", ACCENT, True), (" · done (4.2s)", MUTED)], False),
        ([("  Fixed nginx: removed the stray semicolon in /etc/nginx/nginx.conf:14", TEXT)], False),
        ([("  and verified the config before restarting the service.", TEXT)], False),
        ([("  · 5 steps (logs, ctx, file, bash ×2) · saved 48 KB ctx · vexo trace #1", MUTED)], False),
        ([("maxim@linux:~$ ", SUCCESS)], False),
    ]
    frames.append(compose_base(summary_lines, w, h, fonts))
    durations.append(2600)

    save_gif(frames, ASSETS / "vexo-hero.gif", durations)
    frames[len(frames) // 2].save(SCRATCH / "hero_working.png")
    frames[-1].save(SCRATCH / "hero_summary.png")


def build_todo_web_gif():
    w, h = 960, 448
    fonts = load_fonts(15)
    vexo_line = [("maxim@linux:~$ ", SUCCESS), ("vexo", TEXT)]
    frames = []
    durations = []

    header = [
        (vexo_line, False),
        ([("┃ ", ACCENT), ("› ", ACCENT), ("research ratatui inline TUI and update README", TEXT)], False),
        ([("  ", MUTED), ("enter send · esc exit", MUTED)], False),
    ]
    frames.append(compose_base(header, w, h, fonts))
    durations.append(700)

    # Step 1: todo 0/3 + web search
    for tick in range(2):
        sp = ["·", "•", "●", "•"][tick % 4]
        lines = [
            (vexo_line, False),
            ([("┃ ", ACCENT), ("● ", ACCENT), ("vexo", ACCENT, True)], False),
            ([("┃ ", MUTED), ("todo 0/3 · ", MUTED), ("Search web for Ratatui docs", ACCENT)], False),
            ([("┃ ", ACCENT), (f"{sp} ", WARNING), ("web  ", ACCENT), ("Searching web: ratatui inline viewport", TEXT)], False),
            ([("  ", MUTED), ("ctrl+o details · esc cancel", MUTED)], False),
        ]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(210)

    # Step 2: todo expanded via ctrl+o + ctx_search
    lines = [
        (vexo_line, False),
        ([("┃ ", ACCENT), ("● ", ACCENT), ("vexo", ACCENT, True)], False),
        ([("┃ ", MUTED), ("todo 1/3 · ", MUTED), ("Fetch and index Ratatui docs", ACCENT)], False),
        ([("┃ ", SUCCESS), ("✓ ", SUCCESS), (" Search web for Ratatui docs", TEXT)], False),
        ([("┃ ", ACCENT), ("● ", ACCENT), (" Fetch and index Ratatui docs", ACCENT)], False),
        ([("┃ ", MUTED), ("○ ", MUTED), (" Update README section", MUTED)], False),
        ([("┃ ", ACCENT), ("✓ ", SUCCESS), ("web  ", ACCENT), ("Searching web: ratatui inline viewport", TEXT)], False),
        ([("┃ ", ACCENT), ("● ", WARNING), ("ctx  ", ACCENT), ("Searching indexed context: inline viewport", TEXT)], False),
        ([("  ", MUTED), ("ctrl+o details · esc cancel", MUTED)], False),
    ]
    frames.append(compose_base(lines, w, h, fonts))
    durations.append(1300)

    # Step 3: web_fetch recursive + edit README
    for tick in range(2):
        sp = ["·", "•", "●", "•"][tick % 4]
        lines = [
            (vexo_line, False),
            ([("┃ ", ACCENT), ("● ", ACCENT), ("vexo", ACCENT, True)], False),
            ([("┃ ", MUTED), ("todo 2/3 · ", MUTED), ("Update README section", ACCENT)], False),
            ([("┃ ", ACCENT), ("✓ ", SUCCESS), ("web  ", ACCENT), ("Fetching docs.rs/ratatui (depth 2)", TEXT)], False),
            ([("┃ ", ACCENT), ("✓ ", SUCCESS), ("ctx  ", ACCENT), ("Indexed 31 KB docs into ctx_1", TEXT)], False),
            ([("┃ ", ACCENT), (f"{sp} ", WARNING), ("file ", ACCENT), ("Editing README.md", TEXT)], False),
            ([("│ ", ACCENT), ("- Built with ratatui inline viewport", ERROR)], False),
            ([("│ ", ACCENT), ("+ Built with ratatui 0.30 inline synchronized output", SUCCESS)], False),
            ([("  ", MUTED), ("[y] run  [s] command  [n] cancel", ACCENT)], False),
        ]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(260)

    # Step 4: collapse
    summary = [
        (vexo_line, False),
        ([("◆ ", ACCENT), ("vexo", ACCENT, True), (" · done (6.8s)", MUTED)], False),
        ([("  Researched Ratatui inline viewport docs recursively and updated README.md", TEXT)], False),
        ([("  with the verified API details.", TEXT)], False),
        ([("  · 5 steps (web ×2, ctx, file, todo) · saved 31 KB ctx · vexo trace #14", MUTED)], False),
        ([("maxim@linux:~$ ", SUCCESS)], False),
    ]
    frames.append(compose_base(summary, w, h, fonts))
    durations.append(2600)

    save_gif(frames, ASSETS / "vexo-todo-web.gif", durations)
    frames[-2].save(SCRATCH / "todo_web_working.png")
    frames[-1].save(SCRATCH / "todo_web_summary.png")


def build_update_gif():
    w, h = 960, 224
    fonts = load_fonts(16)

    frames = []
    durations = []

    base = [
        ([("maxim@linux:~$ ", SUCCESS), ("vexo", TEXT)], False),
        ([("◆ ", ACCENT), ("v0.0.3 available (current v0.0.2)", ACCENT, True)], False),
        ([("  ", MUTED), ("[y] update  [n] skip", MUTED)], False),
    ]
    frames.append(compose_base(base, w, h, fonts))
    durations.append(950)

    for tick in range(3):
        sp = ["·", "•", "●", "•"][tick % 4]
        lines = [
            ([("maxim@linux:~$ ", SUCCESS), ("vexo", TEXT)], False),
            ([("◆ ", ACCENT), ("v0.0.3 available (current v0.0.2)", ACCENT, True)], False),
            ([("  ", WARNING), (f"{sp} Downloading and verifying SHA256...", WARNING)], False),
        ]
        frames.append(compose_base(lines, w, h, fonts))
        durations.append(180)

    done_lines = [
        ([("maxim@linux:~$ ", SUCCESS), ("vexo", TEXT)], False),
        ([("◆ ", ACCENT), ("v0.0.3 available (current v0.0.2)", ACCENT, True)], False),
        ([("  ", SUCCESS), ("✓ Updated to v0.0.3.", SUCCESS)], False),
        ([("  ", MUTED), ("enter continue", MUTED)], False),
    ]
    frames.append(compose_base(done_lines, w, h, fonts))
    durations.append(2400)

    save_gif(frames, ASSETS / "vexo-update.gif", durations)
    frames[0].save(SCRATCH / "update_prompt.png")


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

  <!-- Header -->
  <text x="32" y="42" fill="#e6edf3" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="17" font-weight="700">Built-in SQLite FTS5 Context Mode</text>
  <text x="32" y="63" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12.5">Large logs, web pages, and search dumps index locally instead of flooding the model window</text>

  <!-- Metric cards -->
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

  <!-- Compression bar visual -->
  <rect x="32" y="194" width="896" height="46" rx="10" fill="#121822" stroke="#252f3d" stroke-width="1.2"/>
  <text x="48" y="222" fill="#8b949e" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12">window pressure</text>
  <rect x="184" y="204" width="560" height="26" rx="6" fill="url(#barRaw)" opacity="0.88"/>
  <text x="206" y="221" fill="#0d1117" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12.5" font-weight="700">raw stream without indexing</text>
  <rect x="754" y="204" width="152" height="26" rx="6" fill="url(#barDigest)"/>
  <text x="774" y="221" fill="#0d1117" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="12.5" font-weight="700">vexo FTS5 digest</text>

  <!-- Pipeline -->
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
    build_context_mode_svg()
    print("Rendered v0.0.2 assets")
