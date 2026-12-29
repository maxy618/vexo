# vexo

![vexo](assets/banner-v1.gif)

[![Release](https://img.shields.io/github/v/release/maxy618/vexo?color=56d4dd&label=release)](https://github.com/maxy618/vexo/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/maxy618/vexo/ci.yml?branch=main&label=ci)](https://github.com/maxy618/vexo/actions)
[![License](https://img.shields.io/badge/license-PolyForm_Noncommercial_1.0.0-8b949e)](LICENSE)

Minimal inline Linux terminal agent in Rust for small, local, and free LLMs. `vexo` runs Code Mode (`execute`) over a per-call Unix socket, ships executable `@skill` packs including deterministic Document Studio without Vision, and fits into one `7.6 MiB` static binary.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/maxy618/vexo/main/install.sh | sh
```

The script detects `x86_64` or `aarch64`, downloads the latest release, verifies `SHA256SUMS.txt`, and installs `vexo` into `~/.local/bin`.

From source:

```sh
cargo install --locked --git https://github.com/maxy618/vexo vexo-cli
```

## Quick start

`vexo` talks to OpenRouter (default `nvidia/nemotron-3.5-super-vl:free`), Ollama, llama.cpp, or any OpenAI-compatible API. Run it inside your terminal where a command failed. On first launch, `vexo` prompts for your API key and writes `~/.config/vexo/config.toml` with `0600` permissions.

```sh
export OPENROUTER_API_KEY="sk-or-v1-..."
vexo -i
```

For a local model, point `api_base` at your server. Local endpoints skip the API key prompt:

```sh
vexo config --set api_base=http://127.0.0.1:11434/v1
vexo config --set model=qwen2.5:7b
vexo -i
```

## Inline terminal workflow, live steering, and Vex 4.1

`vexo` renders a layered aurora-glass card above your shell prompt, commits compact summary cards to scrollback as each turn finishes, and immediately opens a follow-up composer (`Anything else?`) that keeps multi-turn conversation context alive until you press `Esc` or `Ctrl+C` on an empty prompt.

While the agent works, the bottom composer stays live. Press `Enter` once on a follow-up message to queue it for the next step. Press `Enter` again on the empty box to interrupt immediately and steer the agent mid-stream. Press `Ctrl+O` to open a bounded, scrollable X-Ray inspector with full steps, tool payloads, bridge notes, saved verification contract criteria, and per-step previews. `Up` and `Down` scroll the inspector without flooding the terminal.

When an action requires confirmation, `vexo` embeds a 3-choice confirmation card directly below the last 3 chronological trace steps so you see the actual command and diff immediately instead of agent prose. Use `Left`/`Right` to move between `[ ✓ Yes ]`, `[ ◆ Guide ]`, and `[ ✗ Cancel ]`. `Guide` opens an inline input so you can tell `vexo` what to change or avoid before retrying. Vex reacts in real time to every choice with matching colors, posture, eyes, paws, and captions.

Right beside the output column (never pinned to the far right wall on wide terminals), `crates/vexo-fx` renders Vex 4.1 at 30 FPS: a ceramic fox with coral inner ears, an OLED visor, and two detached articulated paws on 4-spring physics. The choreography engine (`crates/vexo-fx/src/choreography.rs`) packs 190 non-looping micro-behaviors across 14 moods using a 6-slot shuffle bag, smooth mood and caption cross-fades, and a blank breathing row so the sprite never crowds the text. While you type, Vex listens instead of mimicking keystrokes. Each mood rotates through 12 to 16 synonyms (about 200 captions total) with animated dots that re-center on every tick under a moving aurora shimmer. Vex renders onto a floating unclipped overlay buffer (`blit_overlay`) so particles, orbiting gems, and shock rings drift freely over surrounding card text and into transparent bleed lanes and restore every underlying cell cleanly as they pass. The inline renderer (`crates/vexo-tui/src/inline.rs`) batches every repaint into one write, hides the hardware cursor while drawing, diffs dirty row spans, and uses `Clear(UntilNewLine)` instead of trailing padding to prevent flicker.

![vexo inline workflow](assets/demo-inline-fix.gif)

![vexo live follow-up steering and Ctrl+O inspector](assets/demo-live-steer-inspector.gif)

![Vex 4.0 behavior engine](assets/demo-vex-showcase.gif)

## Executable skills, `@` autocomplete, and Document Studio

Type `@` in the input field to open a multi-line autocomplete menu directly under the composer. Use `Up`, `Down`, `PgUp`, `PgDn` to navigate, `Enter` or `Tab` to insert the mention without sending, and `Esc` to dismiss. Valid `@skill`, `@screen`, and `@window` tokens style inline as background pills inside the composer while emails like `user@pptx.org` stay plain text. The same popup and pills work inside the live composer during a run.

Each skill loads with 3 distinct, non-repeating Vex animations (10 families, 30 scenes) with deliberate `1.45s` loading and `1.25s` ready transitions, animated paw gestures, themed aurora captions (`loading @pptx` to `✓ @pptx ready`), and a minimal inline `skil` status chip.

![vexo @skill autocomplete popup and inline pills](assets/demo-skills-autocomplete.gif)

![Vex per-skill animations showcase](assets/demo-skill-fx-showcase.gif)

`vexo` ships 9 built-in skills (`vexo skills`):

- `@pptx`: builds 16:9 OOXML slide decks across 13 layouts (`title`, `section`, `cards`, `bullets`, `two_col`, `stats`, `timeline`, `process`, `comparison`, `chart`, `quote`, `table`, `code`, `image_split`) and 6 gradient themes (`midnight`, `obsidian`, `slate`, `executive`, `editorial`, `clean`), with native Pillow/stdlib chart PNGs, rounded cards with shadows, image embedding, and LibreOffice/pixel verification without Vision.
- `@docx`: builds OOXML Word documents with inline rich runs, running headers and page-number footers, 3 typography presets (`gost` 30/15/20/20 mm 14 pt serif, `modern`, `executive`), and new `cover`, `numbered`, `kpi_row`, `quote`, `divider`, and `image` blocks.
- `@pdf`: builds A4 PDFs through HTML with inline rich runs, running headers and `counter(page) / counter(pages)` footers, 4 presets (`modern`, `report`, `executive`, `gost`), inline SVG charts, timelines, KPI rows, and LibreOffice/WeasyPrint pixel verification.
- `@media`: 7 helpers to probe, trim, transcode, extract audio, extract frames, create 2-pass palette GIFs, and concatenate video/audio.
- `@systemd-ops`: 6 helpers to inspect unit status/logs, list failed units, run offline `systemd-analyze verify` and security exposure scoring, validate calendars, generate hardened `DynamicUser` units, and check boot blame.
- `@net-debug`: 7 helpers for network snapshots, public listening sockets, DNS probes, HTTP probes, TLS certificate checks, nftables/iptables snapshots, and WireGuard audits.
- `@data`: 7 helpers to profile CSVs, compute grouped aggregations, detect z-score anomalies, inspect read-only SQLite schemas and run safe queries, and render PNG bar charts.
- `@linux-rescue`: 6 helpers covering boot/kernel/unit triage, PipeWire/PulseAudio/ALSA diagnostics, storage/Btrfs health, SELinux AVC checks, Wayland session checks, and recent package history.
- `@sec-audit`: 7 helpers for consolidated security reports, listening ports, SSH daemon checks, sysctl flags, SUID search, file permissions, and unit exposure scoring.

When a task does not match a built-in skill, omit `@skill` and the agent auto-matches triggers in English or Russian. After solving a multi-step task, run `vexo distill --name <slug>` to turn the verified trace into a reusable user skill under `~/.config/vexo/skills/`.

## Code Mode (`execute`) and SQLite FTS5 Context Mode

Small models struggle with long sequential tool chains because every round trip re-sends growing history. `vexo` exposes `execute` for Python (`import vexo`) and Bash (`vexo_call <method> <json>`) over an authenticated per-call Unix socket inside a dedicated process group.

Inside one Python script, call `read_file`, `edit_file`, `patch_config`, `set_contract`, `search_system`, `run_shell`, `web_search`, `web_fetch`, `ctx_ingest`, `ctx_search`, `todo`, `load_skill`, `inspect_os`, `docs_local`, `inspect_image`, `desktop_map`, `desktop_act`, and `desktop_screenshot`. Loaded skills mount automatically as `import vexo_skill`. Loops, log indexing, batch edits, and test verification run inside one step while streaming live `BridgeProgress` and `todo` updates to the TUI. Timeouts and cancellation send `SIGKILL` to the child process group and drain pipes with a bounded timeout so background descendants cannot hang the turn.

```python
import vexo

vexo.todo([
    {"id": "1", "title": "Index deploy log", "status": "in_progress"},
    {"id": "2", "title": "Patch every service config", "status": "pending"},
    {"id": "3", "title": "Verify stack", "status": "pending"},
])
log = vexo.read_file("var/log/deploy.log")
digest = vexo.ctx_ingest("deploy.log", log)
matches = vexo.ctx_search("upstream_port")
for svc in ["billing", "worker", "gateway", "collector", "proxy"]:
    path = f"deploy/{svc}.conf"
    text = vexo.read_file(path)
    if "8080" in text:
        vexo.edit_file(path, target="8080", replacement="9440")
res = vexo.run_shell("bash tests/verify.sh")
vexo.todo([
    {"id": "1", "title": "Index deploy log", "status": "done"},
    {"id": "2", "title": "Patch every service config", "status": "done"},
    {"id": "3", "title": "Verify stack", "status": "done"},
])
print("VERIFY:", res["ok"], res["exit_code"])
```

Large outputs from shell commands, file reads, web pages, search results, and `execute` scripts cross a 3.2 KB or 80-line threshold into an in-memory SQLite FTS5 store (`vexo-core/src/ctx_store.rs`). `vexo` returns a compact digest with error lines, head, tail, and a `ctx_N` handle instead of dumping megabytes into the prompt. Baseline system instructions and tool schemas stay under `1,900` estimated tokens.

![vexo Code Mode execute chain](assets/demo-code-mode.gif)

![vexo FTS5 Context Mode architecture](assets/compare-context-mode.svg)

![vexo FTS5 Context Mode demo](assets/demo-context-fts.gif)

## Safe edits, shadow sandbox, transactional undo, offline docs, and desktop automation

- **Safe edits and structured configs**: `edit_file` supports exact targets, symbol lookup, and line ranges, runs a pre-write syntax gate, keeps `.bak` backups, and blocks protected system paths. `config_set` updates TOML, JSON, systemd/INI, `.env`, and sysctl files while preserving comments and layout.
- **Rootless shadow sandbox**: pass `--shadow` to run in an isolated workspace backed by Btrfs/XFS `FICLONE` reflink when available, `fuse-overlayfs` next, and a clean copy fallback on ext4 or tmpfs. Inspect the diff and commit with `--commit-shadow` or discard cleanly.
- **Transactional `vexo undo`**: `edit_file`, `config_set`, `run_shell`, and `execute` snapshot touched files into a SQLite + SHA-256 blob store. Run `vexo undo --list` to inspect sessions and steps, then restore a single step, a full session, or the latest run atomically.
- **Safety confirmation modes**: every shell command and `execute` script combines deterministic rules with model risk assessment. Destructive patterns remain blocked in all modes.

```sh
vexo --confirm auto   # confirm mutating commands, edits, and scripts (default)
vexo --confirm all    # confirm read-only commands too
vexo --confirm none   # skip confirmations (destructive blocks stay active)
```

- **Offline docs, adaptive telemetry, and desktop control**: `search_system(mode="docs_local")` searches installed man pages and Python stdlib modules offline via multi-word token matching, with optional pre-built SQLite FTS5 packs (`vexo docs install systemd|linux-man|python-stdlib|all`). `os_delta` correlates failed units, journal errors, config edits, and package changes across flexible windows (`15m`, `1h`, `boot`, `last_boot`). Mention `@screen` or `@window` to attach an AT-SPI2 semantic UI map capped at 50 elements (plus screenshots when Vision is active) and drive native click, focus, type, launch, and move actions.
- **Verification contracts and Watchdog**: save acceptance criteria and a check command with `contract()` so `vexo` validates completion off-context before accepting `finish()`. `AgentWatchdog` scales step budgets with todo count and injects blunt reality checks when the model loops on failing or repeated non-failing probes.
- **Self-updater**: on startup, `vexo` checks `maxy618/vexo` releases (cached for 4 hours) and prompts with two choices inside the terminal: `[y] update` (downloads, checks `SHA256SUMS.txt`, replaces binary) or `[n] skip` (skips for the current session).

![vexo safety confirmation](assets/demo-safety-confirm.gif)

![vexo live todo and web research](assets/demo-research-todo.gif)

![vexo 2-choice self-updater](assets/demo-self-update.gif)

## Architecture and footprint vs OpenCode

![vexo vs OpenCode footprint](assets/compare-footprint.svg)

![vexo vs OpenCode architecture](assets/compare-architecture.svg)

## Live Benchmarks: vexo v1.0.0 vs OpenCode v2.6.7

Measured live on `nvidia/nemotron-3.5-super-vl:free` via OpenRouter across identical sandboxes, natural user prompts, and strict deterministic verifiers.

![vexo v1.0.0 vs OpenCode v2.6.7 head-to-head](assets/compare-head-to-head.svg)

| Run | vexo v1.0.0 | OpenCode v2.6.7 |
| --- | --- | --- |
| Baseline probe (`"Reply with just OK."`) | `3,038` prompt tok (`2.2x` fewer), `1.85s`, `7.6 MiB` static binary | `6,716` prompt tok, `2.64s`, `258.7 MiB` binary (`34x` larger) |
| T1: Production port lookup | `PASS` (`7` steps, `26.1s`, `14,918` in tok) | `PASS` (`9` steps, `34.1s`, `19,549` in tok) |
| T2: Billing script bugfix | `PASS` (`15` steps, `41.4s`, `49,036` in tok) | `PASS` (`13` steps, `35.2s`, `25,725` in tok) |
| T3: Systemd and sysctl hardening | `PASS 4/4` (exposure `1.5`, `41` steps, `358.5s`, `302,343` in tok, `14 KB ctx`) | `PASS 4/4` (exposure `1.6`, `12` steps, `214.7s`, `28,363` in tok) |
| T4: Python 3.15 stdlib migration | `3/4` checks (`4/4` unit tests `PASS`, `48` steps, `362.6s`, `386,245` in tok) | `FAIL` (`timeout 240.1s`, `0/4` unit tests, `20` steps, `53,716` in tok) |
| T5: Telemetry collector outage | `PASS 6/6` (`PIPELINE_OK`, `62` steps, `435.5s`, `656,171` in tok, `474 KB ctx`) | `1/6` (`timeout 300.1s`, `31` steps, `124,052` in tok) |
| **Overall** | **4/5 strict PASS** (`1,408,713` tok, `173` steps, `491 KB` ctx saved) | **3/5 strict PASS** (`251,405` tok, `85` steps, `2` hard timeouts) |

### Task 1: Production port lookup

Prompt: `my billing service won't connect in prod, what port is it actually configured to listen on? the docs say 3000`

`vexo` used Code Mode to list the directory, read `README.txt`, `docker-compose.yml`, `billing.service`, `prod.env`, and `dev.env`, and reported `127.0.0.1:9473` with TLS enabled in `7` steps (`26.1s`) versus OpenCode's `9` steps (`34.1s`).

![Task 1 demo](assets/bench-task-1.gif)

### Task 2: Billing script bugfix

Prompt: `this billing script keeps crashing or printing the wrong totals when i run it, can you find what's broken and fix it?`

`vexo` patched both bugs (`pricing.py` discount sign and `formatter.py` blank CSV line handling), ran the verifier, and produced `TOTAL=247.50` with `REPORT_OK`.

![Task 2 demo](assets/bench-task-2.gif)

### Task 3: Systemd and sysctl hardening

Prompt: `we're prepping deploy/worker.service, deploy/worker.timer, and deploy/99-hardening.conf for prod on linux. systemd-analyze flags errors and shows an exposure score around 9.4, the timer schedule gets rejected, and security review flagged the sysctl defaults as insecure. harden the service to offline exposure <= 2.0 while still letting it write to its StateDirectory and reach outbound HTTPS, fix the timer to run every 15 minutes with catch-up on missed runs, and harden the sysctl config`

`vexo` loaded `@systemd-ops`, checked offline exposure with `systemd-analyze security --offline=true`, hardened the unit from `9.4` down to `1.5`, fixed `OnCalendar=*:0/15` with `Persistent=true`, and flipped all 8 sysctl flags (`PASS 4/4`).

![Task 3 demo](assets/bench-task-3.gif)

### Task 4: Python 3.15 stdlib migration

Prompt: `we upgraded this server to python 3.15 and want to drop the third-party zstandard dependency in archive_tool/, switch the HTML report renderer to python's native template strings so untrusted values are always escaped, and fix the schema inspector that broke after the upgrade. tests/test_archive_tool.py is failing right now; migrate the code to python 3.15's stdlib modules and get all tests passing`

`vexo` migrated `compressor.py` to `compression.zstd` and `html_report.py` to PEP 750 `string.templatelib` template strings, and solved `schema.py` with `from __future__ import annotations` (`4/4` unit tests passed in `0.011s`). The verifier check looking for a literal `annotationlib` import did not match that valid fix, marking the strict run `3/4`. OpenCode timed out at `240s` with `0/4` tests passing.

![Task 4 demo](assets/bench-task-4.gif)

### Task 5: Telemetry collector outage

Prompt: `after upgrading this host to fedora 45 (python 3.15) and rolling the collector deployment, our telemetry pipeline broke completely. tests/verify_pipeline.py is failing, errors are piling up in var/log/collector.log, and deploy/collector.service fails systemd checks. track down what broke across the service and get the pipeline green`

`vexo` indexed the `462 KiB` log (`5,500` lines) in FTS5 (`474 KB` saved), reloaded `@systemd-ops`, repaired the codec (`compression.zstd`), validator annotations, HMAC-SHA256 ingest deduplication, config keys, and systemd unit hardening (`exposure 1.6`), achieving `PASS 6/6` (`PIPELINE_OK`). OpenCode timed out at `300s` with `1/6` checks passing.

![Task 5 demo](assets/bench-task-5.gif)

## Commands

| Command | Purpose |
| --- | --- |
| `vexo` / `vexo -i` | Open the inline composer |
| `vexo "fix nginx"` | Run a prompt immediately |
| `vexo -m <model>` | Override the model for one run |
| `vexo --confirm auto\|all\|none` | Override confirmation mode for one run |
| `vexo --shadow [--commit-shadow]` | Run inside an isolated rootless shadow workspace |
| `vexo undo [--list \| --session <id> \| --step <id> \| -y]` | Preview and atomically restore file changes |
| `vexo distill [id] --name <slug>` | Distill a verified trace into an executable skill pack |
| `vexo skills [--search <q>]` | List or FTS5-search installed skill packs |
| `vexo docs [list \| install <pack>]` | Inspect or build offline SQLite FTS5 documentation packs |
| `vexo trace [id]` / `vexo trace --list` | Inspect saved commands, outputs, context savings, and reasoning |
| `vexo update [--check]` | Check GitHub or install the latest release |
| `vexo config [--show \| --init \| --set k=v]` | Inspect redacted config or update settings (`model`, `api_base`, `api_key`, `confirm_mode`, `search_provider`, `search_api_key`, `searxng_url`, `auto_update_check`, `escalation_model`, `vision_mode`, `max_steps`) |
| `vexo init bash\|zsh\|fish` | Print shell hook for local command history capture |

## License

[PolyForm Noncommercial License 1.0.0](LICENSE) with Required Notice: Copyright (c) 2026 Maxim (`maxy618`). Free for personal, educational, and noncommercial use. Commercial use, hosted services, resale, or incorporation into commercial products requires a paid commercial license. Contact Maxim (`maxy618`) to arrange commercial licensing.
